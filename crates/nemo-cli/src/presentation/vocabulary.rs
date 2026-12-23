//! Vocabulaire français du rendu générique : libellés des clés JSON et valeurs d'états.
//!
//! Le repli générique ne doit jamais montrer une clé technique ni un état anglais ; les
//! commandes qui ont une vue dédiée n'en dépendent pas. Les clés inconnues restent lisibles
//! (le trait bas devient une espace), mais toute clé émise par une commande de Nemo devrait
//! figurer ici : `every_label_is_french` garde la liste cohérente.

/// Libellé français d'une clé JSON.
pub(super) fn key_label(key: &str) -> Option<&'static str> {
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
        _ => return None,
    })
}

/// Valeur d'état ou de type que Nemo écrit en anglais dans ses documents, rendue en
/// français pour l'humain (le `--json` garde la valeur d'origine).
pub(super) fn state_label(value: &str) -> Option<&'static str> {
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
}
