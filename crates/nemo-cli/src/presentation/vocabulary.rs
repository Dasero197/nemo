//! Vocabulaire français du rendu générique : libellés des clés JSON et valeurs d'états.
//!
//! Le repli générique ne doit jamais montrer une clé technique ni un état anglais ; les
//! commandes qui ont une vue dédiée n'en dépendent pas. Les clés inconnues restent lisibles
//! (le trait bas devient une espace), mais toute clé émise par une commande de Nemo devrait
//! figurer ici : `every_label_is_french` garde la liste cohérente.

/// Libellé français d'une clé JSON.
pub(crate) fn key_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "id" | "ref" => "Référence",
        "name" => "Nom",
        "title" => "Titre",
        "label" => "Libellé",
        "slug" => "Dossier",
        "status" | "state" | "review_state" => "État",
        "outcome" => "Résultat",
        "created" => "Créé",
        "created_at" => "Créé le",
        "updated_at" => "Modifié le",
        "approved_at" => "Approuvé le",
        "archived_at" => "Archivé le",
        "started_at" => "Début",
        "finished_at" | "completed_at" | "ended_at" => "Fin",
        "since" => "Depuis le",
        "until" => "Jusqu'au",
        "date" => "Date",
        "session_date" => "Date de séance",
        "kind" | "question_type" => "Type",
        "source_kind" => "Provenance",
        "media_kind" => "Média",
        "relation_kind" => "Type de relation",
        "origin" => "Origine",
        "size_bytes" | "total_bytes" => "Taille",
        "sha256" => "Empreinte SHA-256",
        "original_name" => "Nom d'origine",
        "stored_path" | "path" => "Chemin",
        "database" => "Base de données",
        "vault" | "vault_path" => "Vault",
        "timezone" => "Fuseau horaire",
        "vault_id" => "Identifiant du vault",
        "schema_version" => "Version du schéma",
        "initialized_at" => "Initialisé le",
        "academic_year_id" | "year_id" => "Année",
        "course_id" => "Cours",
        "session_id" => "Séance",
        "material_id" => "Ressource",
        "topic_id" => "Notion",
        "parent_id" | "parent_topic_id" => "Notion parente",
        "source_topic_id" => "Notion d'origine",
        "target_topic_id" => "Notion cible",
        "suggested_topic_id" => "Notion visée",
        "job_id" => "Traitement",
        "run_id" => "Run",
        "question_id" => "Question",
        "question_version_id" => "Version de question",
        "operation_id" => "Opération",
        "capture_id" => "Capture",
        "active_year" => "Année active",
        "active_year_id" => "Année active (réf.)",
        "current_context" => "Contexte courant",
        "current_course" => "Cours courant",
        "current_course_slug" => "Dossier du cours courant",
        "current_session" => "Séance courante",
        "recent_sessions" => "Séances récentes",
        "context" => "Contexte",
        "history_preserved" => "Historique conservé",
        "summary" => "Résumé",
        "description" => "Description",
        "aliases" => "Alias",
        "alias" => "Alias",
        "evidence" => "Preuves",
        "quote_or_excerpt" => "Citation",
        "page_number" => "Page",
        "confidence" => "Confiance",
        "reason" => "Justification",
        "metadata" => "Métadonnées",
        "detected_mime_type" => "Type MIME détecté",
        "detected_signature" => "Signature détectée",
        "imported_from" => "Importé depuis",
        "noise_sample_duration_ms" => "Durée de l'échantillon de bruit",
        "duration_ms" => "Durée",
        "linked" | "session_linked" => "Rattaché à la séance",
        "progress" => "Avancement",
        "attempt_count" => "Tentatives",
        "job_type" => "Type de traitement",
        "runs" => "Exécutions",
        "options" => "Options",
        "input_manifest_path" => "Manifeste d'entrée",
        "ocr_languages" => "Langues OCR",
        "low_text_char_threshold" => "Seuil de texte faible",
        "request_count" => "Requêtes",
        "success_count" | "succeeded_count" => "Réussies",
        "failure_count" | "failed_count" => "Échecs",
        "total" => "Total",
        "groups" => "Groupes",
        "cooldowns" => "Pauses",
        "provider" | "provider_profile" | "provider_profile_id" => "Fournisseur",
        "model" => "Modèle",
        "currency" => "Devise",
        "cost_by_currency" => "Coût par devise",
        "reserved_output_tokens" => "Jetons de sortie réservés",
        "reported_total_tokens" => "Jetons déclarés",
        "input_tokens" => "Jetons d'entrée",
        "output_tokens" => "Jetons de sortie",
        "inspection" => "Inspection",
        "audio_streams" => "Flux audio",
        "bit_rate_bps" => "Débit",
        "sample_rate_hz" => "Fréquence d'échantillonnage",
        "channels" => "Canaux",
        "channel_layout" => "Disposition des canaux",
        "codec" | "codec_name" => "Codec",
        "removed" => "Retiré",
        "removal" => "Retrait",
        "profiles" => "Profils",
        "text" => "Texte",
        "statement" | "prompt" => "Énoncé",
        "options_is_correct" | "is_correct" => "Correcte",
        "correct_option_ids" => "Réponses correctes",
        "explanation" => "Explication",
        "version_state" => "État de la version",
        "question_state" => "État de la question",
        "warnings" => "Avertissements",
        "source" => "Source",
        "target" => "Cible",
        "count" => "Nombre",
        "allow_insecure_http" => "HTTP non chiffré autorisé",
        "base_url" => "Adresse",
        "capabilities" => "Capacités",
        "model_contract" => "Contrat du modèle",
        "context_accounting" => "Comptabilisation du contexte",
        "context_safety_reserve_tokens" => "Réserve de sécurité du contexte (jetons)",
        "context_utilization_percent" => "Part du contexte utilisée (%)",
        "max_estimation_error_percent" => "Erreur d'estimation tolérée (%)",
        "output_estimation" => "Estimation de la sortie",
        "expected_output_percent_of_input" => "Sortie attendue (% de l'entrée)",
        "map_output_percent" => "Sortie par morceau (%)",
        "output_escalation_multiplier" => "Multiplicateur d'escalade de la sortie",
        "reduce_group_shrink_percent" => "Réduction des groupes de synthèse (%)",
        "reduce_output_percent" => "Sortie de synthèse (%)",
        "single_shot_output_percent" => "Sortie en un seul appel (%)",
        "output_safety_reserve_tokens" => "Réserve de sécurité de la sortie (jetons)",
        "output_utilization_percent" => "Part de la sortie utilisée (%)",
        "request_accounting" => "Surcoût des requêtes",
        "fixed_overhead_tokens" => "Surcoût fixe (jetons)",
        "per_message_overhead_tokens" => "Surcoût par message (jetons)",
        "per_tool_overhead_tokens" => "Surcoût par outil (jetons)",
        "tokenizer" => "Décompte des jetons",
        "allow_estimator_fallback" => "Repli sur l'estimation autorisé",
        "backend" => "Méthode",
        "counting_scope" => "Portée du décompte",
        "encoding" => "Encodage",
        "revision" => "Révision",
        "tokenizer_file" => "Fichier du décompteur",
        "uncertainty_percent" => "Incertitude (%)",
        "retry_policy" => "Reprises",
        "base_delay_ms" => "Délai de base",
        "jitter_percent" => "Variation aléatoire (%)",
        "max_attempts" => "Tentatives maximales",
        "max_delay_ms" => "Délai maximal",
        "max_retry_after_seconds" => "Attente maximale demandée par le fournisseur (s)",
        "runtime" => "Exécution",
        "cooldown_base_seconds" => "Pause de base (s)",
        "cooldown_max_seconds" => "Pause maximale (s)",
        "daily_reset_time" => "Heure de remise à zéro quotidienne",
        "daily_reset_timezone" => "Fuseau de la remise à zéro",
        "max_concurrent_requests" => "Requêtes simultanées maximales",
        "max_quota_wait_seconds" => "Attente maximale de quota (s)",
        "max_requests_per_day" => "Requêtes maximales par jour",
        "max_requests_per_minute" => "Requêtes maximales par minute",
        "max_tokens_per_day" => "Jetons maximaux par jour",
        "max_tokens_per_minute" => "Jetons maximaux par minute",
        "quota_group" => "Groupe de quota",
        "structured_output_mode" => "Mode de sortie structurée",
        "temperature" => "Température",
        "timeout_seconds" => "Délai d'expiration (s)",
        "token_budget_ratios" => "Répartition des budgets de jetons",
        "context_overhead_divisor" => "Diviseur du surcoût de contexte",
        "map_input_context_divisor" => "Diviseur d'entrée par morceau",
        "map_output_capacity_divisor" => "Diviseur de sortie par morceau",
        "reduce_fan_in_divisor" => "Diviseur d'agrégation de synthèse",
        "reduce_fan_in_multiplier" => "Multiplicateur d'agrégation de synthèse",
        "reduce_input_context_divisor" => "Diviseur d'entrée de synthèse",
        "reduce_output_capacity_divisor" => "Diviseur de sortie de synthèse",
        "single_shot_input_context_divisor" => "Diviseur d'entrée en un seul appel",
        "single_shot_output_capacity_divisor" => "Diviseur de sortie en un seul appel",
        "single_shot_output_compression_divisor" => "Diviseur de compression en un seul appel",
        "tokens_per_byte_denominator" => "Jetons par octet (dénominateur)",
        "tokens_per_byte_numerator" => "Jetons par octet (numérateur)",
        "usable_budgets" => "Budgets utilisables",
        "unavailable" => "Indisponible",
        "connection" => "Connexion",
        "credential_env" => "Variable de la clé",
        "large_context_confirmed" => "Grand contexte confirmé (jetons)",
        "max_context_tokens" => "Contexte maximal (jetons)",
        "max_input_tokens" => "Entrée maximale (jetons)",
        "max_supported_output_tokens" => "Sortie maximale (jetons)",
        "fallback_profiles" => "Profils de secours",
        "pricing" => "Tarif",
        "version" => "Version",
        "input_per_million" => "Entrée par million de jetons",
        "output_per_million" => "Sortie par million de jetons",
        "discovered" => "Valeurs découvertes",
        "refreshed_at" => "Actualisé le",
        "safe_input_tokens" => "Entrée sûre (jetons)",
        "safe_output_tokens" => "Sortie sûre (jetons)",
        "nominal_input_tokens" => "Entrée nominale (jetons)",
        "nominal_output_tokens" => "Sortie nominale (jetons)",
        "item_id" => "Élément",
        "run_reference" => "Run",
        "review_revision" => "Révision de la revue",
        "snapshot_path" => "Instantané de la revue",
        "profile" => "Profil",
        "cleared" => "Pauses levées",
        "quota_key" => "Clé de quota",
        "consecutive_failures" => "Échecs consécutifs",
        "job_state" => "État du traitement",
        "run_state" => "État du run",
        "ai_operation_state" => "État de l'opération IA",
        "ai_operation_id" => "Opération IA",
        "ai_run" => "Opération IA",
        "generation_mode" | "mode" => "Mode de génération",
        "calibrated_output_percent" => "Sortie calibrée (% de l'entrée)",
        "token_usage" => "Jetons",
        "can_resume" => "Reprise possible",
        "diagnostic" => "Diagnostic",
        "failure_code" => "Cause de l'échec",
        "operation_type" => "Type d'opération",
        "semantic_version" => "Version sémantique",
        "input_fingerprint" => "Empreinte des entrées",
        "executions" => "Exécutions",
        "report" => "Rapport",
        "map_units" => "Unités Map",
        "reduce_levels" => "Niveaux de synthèse",
        "reused_checkpoints" => "Étapes réutilisées",
        "served_profile_ids" => "Profils ayant répondu",
        "elapsed_ms" => "Durée écoulée",
        "usage" => "Consommation",
        "reused_result" => "Résultat réutilisé",
        "estimated_input_tokens" => "Jetons d'entrée estimés",
        "reported_input_tokens" => "Jetons d'entrée déclarés",
        "reported_output_tokens" => "Jetons de sortie déclarés",
        "quota_wait_ms" => "Attente de quota",
        "uncosted_count" => "Tentatives sans tarif",
        "repeated_attempt_count" => "Tentatives répétées",
        "input_audio_bytes" => "Audio envoyé",
        "input_audio_ms" => "Durée d'audio envoyée",
        "validated_steps" => "Étapes validées",
        "stage" => "Étape",
        "prompt_version" => "Version de la consigne",
        "map_calls" => "Appels Map",
        "reduce_calls" => "Appels de synthèse",
        "source_questions_calls" => "Appels des questions sources",
        "total_calls" => "Appels au total",
        "planned_input_tokens" => "Jetons d'entrée prévus",
        "source_tokens" => "Jetons des sources",
        "amplification_tenths" => "Amplification (dixièmes)",
        "content_tokens_per_call" => "Jetons de source par appel",
        "source_questions_planned" => "Questions sources planifiées",
        "enrichment_not_counted" => "Enrichissement non compté",
        "fixed_instruction_percent" => "Consignes fixes (%)",
        "provider_kind" => "Type de fournisseur",
        "session_title" => "Séance",
        "item_count" => "Éléments",
        "approved_items" => "Éléments approuvés",
        "active_version_id" => "Version active (réf.)",
        "removed_resources" => "Ressources retirées",
        "directory" => "Dossier",
        "is_default" => "Par défaut",
        "default_config" => "Configuration",
        "configuration_error" => "Problème de configuration",
        "sample_format" => "Format d'échantillon",
        "transport" => "Transport",
        "exclusions" => "Non exporté",
        "action" => "Action",
        "business_key" => "Clé métier",
        "workload" => "Charge prévue",
        "ai_report" => "Rapport IA",
        _ => return None,
    })
}

/// Texte d'une valeur d'état pour l'humain : son libellé français, ou la valeur telle quelle
/// quand le vocabulaire ne la connaît pas (texte saisi, message déjà en français).
pub(crate) fn state_text(value: &str) -> String {
    state_label(value).map_or_else(|| value.to_owned(), str::to_owned)
}

/// Famille de données que l'export d'un package laisse de côté, en français ; un identifiant
/// inconnu (package plus récent) reste tel quel.
pub(crate) fn exclusion_label(id: &str) -> String {
    match id {
        "provider_credentials" => "clés des fournisseurs IA",
        "quiz_attempts" => "tentatives de quiz",
        "quiz_plans" => "plans de quiz",
        "question_reports" => "signalements de questions",
        "pending_topic_suggestions" => "suggestions de notions en attente",
        "review_iterations" => "itérations de revue",
        "navigation_context" => "contexte de navigation",
        "logs" => "journaux",
        "archived_materials" => "ressources archivées",
        other => return other.to_owned(),
    }
    .to_owned()
}

/// Cause d'un échec en français. Les codes techniques stables que Nemo écrit dans ses
/// manifestes et les codes courts des fournisseurs sont traduits ; un texte déjà lisible
/// (« HTTP 500 », « quota RPM atteint ») reste tel quel.
pub(crate) fn failure_code_label(code: &str) -> String {
    match code {
        "digest_generation_failed" => "la génération du digest a échoué",
        "digest_validation_error" => "le résultat du modèle ne respecte pas le contrat attendu",
        "core_error" => "une opération du noyau de Nemo n'a pas pu aboutir",
        "configuration_error" => "la configuration de Nemo est invalide ou incompatible",
        "backup_error" => "la sauvegarde ou la restauration a échoué",
        "domain_error" => "les données ne respectent pas les règles de Nemo",
        "persistence_error" => "la lecture ou l'écriture des données a échoué",
        "vault_error" => "l'accès au vault a échoué",
        "document_error" => "le traitement du document a échoué",
        "provider_error" => "le fournisseur IA n'a pas pu répondre",
        "export_error" => "la génération de l'export a échoué",
        "search_error" => "la recherche a échoué",
        "operation_cancelled" => "opération annulée",
        "model_outcome_blocked" => "le modèle a bloqué la génération",
        "empty_digest" | "digest_empty" => "le digest ne contient aucun élément",
        other => return nemo_ai::failure_code_label(other).unwrap_or(other).to_owned(),
    }
    .to_owned()
}

/// Valeur d'état ou de type que Nemo écrit en anglais dans ses documents, rendue en
/// français pour l'humain (le `--json` garde la valeur d'origine).
pub(crate) fn state_label(value: &str) -> Option<&'static str> {
    Some(match value {
        "initialized" => "initialisé",
        "selected" => "sélectionné",
        "cleared" => "effacé",
        "rebuilt" => "reconstruit",
        "archived" => "archivé",
        "unarchived" => "désarchivé",
        "linked" => "rattaché",
        "unlinked" => "détaché",
        "opened" => "ouvert",
        "approved" => "approuvé",
        "pending" => "en attente",
        "accepted" => "accepté",
        "rejected" => "rejeté",
        "removed" => "retiré",
        "discarded" => "supprimé",
        "not_found" => "introuvable",
        "created" => "créé",
        "updated" => "mis à jour",
        "exported" => "exporté",
        "deleted" => "supprimé",
        "renamed" => "renommé",
        "merged" => "fusionné",
        "attached" => "rattaché",
        "detached" => "détaché",
        "related" => "relié",
        "queued" => "en file",
        "running" => "en cours",
        "succeeded" | "success" | "ok" => "réussi",
        "completed" | "complete" => "terminé",
        "failed" | "error" => "échoué",
        "cancelled" | "canceled" => "annulé",
        "interrupted" => "interrompu",
        "stale" => "périmé",
        "ready" => "prêt",
        "draft" => "brouillon",
        "active" => "actif",
        "inactive" => "inactif",
        "sensitive" => "confidentiel",
        "normal" => "normal",
        "withheld" => "retiré",
        "new" => "nouvelle",
        "sources_added" => "sources ajoutées",
        "processing" => "en traitement",
        "needs_review" => "à relire",
        "ready_for_revision" => "prêt pour la révision",
        "open" => "ouvert",
        "closed" => "fermé",
        "text" => "texte",
        "audio" => "audio",
        "pdf" => "PDF",
        "image" => "image",
        "document" => "document",
        "manual" => "manuelle",
        "assistant" => "assistant",
        "local_file" => "fichier local",
        "professor_lecture" => "cours oral du professeur",
        "professor_material" => "support du professeur",
        "exercise" => "exercice",
        "lab_report" => "compte rendu de TP",
        "personal_note" => "note personnelle",
        "external_reference" => "référence externe",
        "other" => "autre",
        "related_to" => "est lié à",
        "prerequisite_of" => "est un prérequis de",
        "part_of" => "fait partie de",
        "contrasts_with" => "s'oppose à",
        "profiles_detached" => "profils détachés",
        "shared_window" => "fenêtre partagée",
        "separate_input_output" => "entrée et sortie séparées",
        "provider_estimate" => "estimation du fournisseur",
        "tiktoken" => "tiktoken",
        "hugging_face" => "Hugging Face",
        "sentence_piece" => "SentencePiece",
        "provider_reported" => "décompte du fournisseur",
        "text_only" => "texte seul",
        "chat_messages" => "messages de conversation",
        "chat_messages_and_tools" => "messages et outils",
        "provider_specific" => "propre au fournisseur",
        "protocol_default" => "défaut du protocole",
        "json_schema" => "schéma JSON",
        "json_object" => "objet JSON",
        "text_generation" => "génération de texte",
        "decision" => "décision",
        "transcription" => "transcription",
        "embeddings" => "vecteurs sémantiques",
        "one_shot" => "en un seul appel",
        "map" => "découpage",
        "reduce" => "synthèse",
        "result" => "résultat",
        "map_reduce" => "découpage puis synthèse",
        "normalized" => "normalisé",
        "original" => "original",
        "lan" => "réseau local",
        "single_choice" => "choix unique",
        "multi_select" => "choix multiples",
        "true_false" => "vrai ou faux",
        "open_question" => "question ouverte",
        "in_progress" => "en cours",
        "abandoned" => "abandonnée",
        "disabled" => "désactivée",
        "shared-window" => "fenêtre partagée",
        "separate-input-output" => "entrée et sortie séparées",
        "refreshed" => "actualisé",
        "unchanged" => "inchangé",
        "valid" => "valide",
        "saved" => "enregistré",
        "restored" => "restauré",
        "imported" => "importé",
        "pushed" => "poussé",
        "reset" => "réinitialisé",
        "resolved" => "résolu",
        "unresolved" => "non résolu",
        "committed" => "validé",
        "editing" => "en modification",
        "configured" => "configuré",
        "compatible" => "compatible",
        "incompatible" => "incompatible",
        "up_to_date" => "à jour",
        "not_installed" => "non installé",
        "not_started" => "non démarré",
        "no_candidates" => "aucun candidat",
        "integrity_valid" => "intégrité vérifiée",
        "confirmation_required" => "confirmation requise",
        "missing_or_invalid" => "absent ou invalide",
        "invalid_or_missing" => "invalide ou absent",
        "validated" => "validé",
        "catalog" => "catalogue",
        "reconciled_pending_validation" => "rapproché, validation en attente",
        "year_selected" => "année sélectionnée",
        "context_selected" => "contexte sélectionné",
        "connection_saved" => "connexion enregistrée",
        "connection_removed" => "connexion retirée",
        "credential_saved" => "clé enregistrée",
        "profiles_attached" => "profils rattachés",
        "budget_ratios_saved" => "répartition des budgets enregistrée",
        "model_contract_saved" => "contrat du modèle enregistré",
        "tokenizer_saved" => "décompte des jetons enregistré",
        "runtime_saved" => "exécution enregistrée",
        "retry_policy_saved" => "reprises enregistrées",
        "request_accounting_saved" => "surcoût des requêtes enregistré",
        "pricing_saved" => "tarif enregistré",
        "context_limit_saved" => "limite de contexte enregistrée",
        "fallbacks_saved" => "profils de secours enregistrés",
        "cooldowns_cleared" => "pauses levées",
        "themes_listed" => "thèmes listés",
        "theme_created" => "thème créé",
        "theme_validated" => "thème validé",
        "theme_demo_created" => "démonstration créée",
        "typst_source_created" => "source Typst créée",
        "pdf_created" => "PDF créé",
        "builds_listed" => "compilations listées",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{key_label, state_label};

    fn collect_keys(value: &serde_json::Value, missing: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, child) in fields {
                    if key_label(key).is_none() {
                        missing.push(key.clone());
                    }
                    collect_keys(child, missing);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    collect_keys(item, missing);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn every_key_of_a_provider_profile_and_its_budgets_has_a_french_label() {
        let mut profile = nemo_ai::ProviderProfile::new(
            "local".to_owned(),
            nemo_ai::ProviderKind::OpenAiCompatible,
            "m".to_owned(),
        );
        profile.max_context_tokens = Some(8_000);
        profile.max_supported_output_tokens = Some(2_000);
        profile.max_input_tokens = Some(7_000);
        profile.large_context_confirmed = Some(8_000);
        profile.connection = Some("c".to_owned());
        profile.credential_env = Some("K".to_owned());
        profile.fallback_profiles = vec!["autre".to_owned()];
        profile.discovered.max_context_tokens = Some(8_000);
        profile.discovered.max_supported_output_tokens = Some(2_000);
        profile.discovered.max_requests_per_minute = Some(1);
        profile.discovered.max_tokens_per_minute = Some(1);
        profile.discovered.max_requests_per_day = Some(1);
        profile.discovered.refreshed_at = Some("2026-01-01T00:00:00Z".to_owned());
        profile.pricing = Some(nemo_ai::ProviderPricing {
            version: "1".to_owned(),
            currency: "EUR".to_owned(),
            input_per_million: 1.0,
            output_per_million: 2.0,
        });
        let budgets =
            nemo_ai::BudgetEngine::usable(&profile).map(|budgets| serde_json::json!(budgets));
        let document = serde_json::json!({
            "provider_profile": profile,
            "usable_budgets": budgets.unwrap_or_default(),
        });
        let mut missing = Vec::new();
        collect_keys(&document, &mut missing);
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "clés sans libellé français : {missing:?}");
    }

    #[test]
    fn every_label_is_french() {
        for key in [
            "database",
            "recent_sessions",
            "noise_sample_duration_ms",
            "cost_by_currency",
            "audio_streams",
        ] {
            let label = key_label(key).unwrap_or_default();
            assert!(!label.is_empty(), "{key}");
            assert!(!label.contains('_'), "{label}");
        }
        assert_eq!(state_label("succeeded"), Some("réussi"));
        assert_eq!(state_label("texte libre"), None);
    }

    /// Document de diagnostic d'un run Digest tel que l'assemble `digest_run_diagnostics`,
    /// avec les vrais types du moteur pour l'opération IA, son rapport et sa consommation.
    fn diagnostics_document() -> serde_json::Value {
        let usage = nemo_ai::AiUsageSummary {
            request_count: 1,
            succeeded_count: 1,
            failed_count: 0,
            estimated_input_tokens: 1,
            reported_input_tokens: 1,
            reported_output_tokens: 1,
            reported_total_tokens: 2,
            duration_ms: 5,
            quota_wait_ms: 0,
            cost_by_currency: std::collections::BTreeMap::new(),
            uncosted_count: 0,
            repeated_attempt_count: 0,
            reserved_output_tokens: 10,
            input_audio_bytes: 0,
            input_audio_ms: 0,
        };
        let now = chrono::Utc::now();
        let record = nemo_ai::AiRunRecord {
            schema_version: 1,
            operation_id: "op".to_owned(),
            operation_type: "digest".to_owned(),
            semantic_version: "1".to_owned(),
            business_key: Some("k".to_owned()),
            input_fingerprint: "f".to_owned(),
            state: nemo_ai::AiRunState::Failed,
            executions: 2,
            created_at: now,
            updated_at: now,
            failure_code: Some("invalid_result".to_owned()),
            report: Some(nemo_ai::AiExecutionReport {
                operation_id: "op".to_owned(),
                mode: nemo_ai::AiExecutionMode::MapReduce,
                map_units: 2,
                reduce_levels: 1,
                reused_checkpoints: 0,
                provider_profile_id: "p".to_owned(),
                model: "m".to_owned(),
                served_profile_ids: vec!["p".to_owned()],
                elapsed_ms: 10,
                usage: Some(usage),
                reused_result: false,
                calibrated_output_percent: Some(10),
            }),
            calibrated_output_percent: Some(10),
        };
        serde_json::json!({
            "run_reference": "r",
            "provider_profile_id": "p",
            "model": "m",
            "status": "failed",
            "job_state": "failed",
            "run_state": "failed",
            "generation_mode": "map_reduce",
            "token_usage": {"input_tokens": 1},
            "calibrated_output_percent": 10,
            "workload": {
                "map_calls": 1, "reduce_calls": 1, "source_questions_calls": 1,
                "total_calls": 3, "planned_input_tokens": 1, "source_tokens": 1,
                "amplification_tenths": 10, "content_tokens_per_call": 1,
                "source_questions_planned": true, "enrichment_not_counted": true,
                "fixed_instruction_percent": 10
            },
            "ai_operation_id": "op",
            "ai_run": record,
            "can_resume": true,
            "diagnostic": "d",
        })
    }

    #[test]
    fn every_key_of_a_digest_run_diagnostic_and_a_review_outcome_has_a_french_label() {
        let mut missing = Vec::new();
        collect_keys(&diagnostics_document(), &mut missing);
        collect_keys(
            &serde_json::json!({
                "run_reference": "r", "session_id": "s", "item_id": "i",
                "review_state": "approved", "review_revision": 1, "snapshot_path": "p"
            }),
            &mut missing,
        );
        collect_keys(
            &serde_json::json!({"status": "cooldowns_cleared", "profile": "p", "cleared": 1}),
            &mut missing,
        );
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "clés sans libellé français : {missing:?}");
    }

    /// Tout état écrit par un dispatcher dans `"status": "..."` a un libellé français : ces
    /// identifiants internes ne doivent jamais sortir tels quels dans le repli générique.
    #[test]
    fn every_status_literal_emitted_by_the_cli_has_a_french_label() {
        fn visit(directory: &std::path::Path, missing: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(directory) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, missing);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    for part in text.split("\"status\"").skip(1) {
                        let Some(rest) = part.trim_start().strip_prefix(':') else {
                            continue;
                        };
                        let Some(rest) = rest.trim_start().strip_prefix('"') else {
                            continue;
                        };
                        let value = rest.split('"').next().unwrap_or("");
                        if !value.is_empty()
                            && value.chars().all(|c| c.is_ascii_lowercase() || c == '_')
                            && state_label(value).is_none()
                        {
                            missing.push(format!("{} : {value}", path.display()));
                        }
                    }
                }
            }
        }
        let mut missing = Vec::new();
        visit(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut missing);
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "états sans libellé français :\n{}", missing.join("\n"));
    }

    #[test]
    fn failure_codes_and_export_exclusions_read_in_french() {
        for code in [
            "invalid_result",
            "digest_generation_failed",
            "digest_validation_error",
            "core_error",
            "provider_error",
            "cannot_reduce",
        ] {
            let label = super::failure_code_label(code);
            assert!(!label.contains('_'), "{code} -> {label}");
        }
        assert_eq!(super::failure_code_label("HTTP 500"), "HTTP 500");
        // Codes courts des fournisseurs (journal de bascule, colonne Échec).
        for (code, label) in [
            ("timeout", "délai de réponse dépassé"),
            ("transport", "connexion au fournisseur impossible"),
            ("cooldown actif", "profil en pause après des erreurs répétées"),
            ("chaîne fallback épuisée", "profils de secours épuisés"),
        ] {
            assert_eq!(super::failure_code_label(code), label);
        }
        for id in [
            "provider_credentials",
            "quiz_attempts",
            "quiz_plans",
            "question_reports",
            "pending_topic_suggestions",
            "review_iterations",
            "navigation_context",
            "logs",
            "archived_materials",
        ] {
            assert!(!super::exclusion_label(id).contains('_'), "{id}");
        }
        assert_eq!(super::state_text("shared-window"), "fenêtre partagée");
        assert_eq!(super::state_text("needs_review"), "à relire");
    }
}
