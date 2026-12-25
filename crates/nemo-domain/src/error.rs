use thiserror::Error;

/// Erreurs résultant d'une violation des invariants du domaine.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum DomainError {
    /// Un champ ne respecte pas les règles métier.
    #[error("{} invalide : {message}", field_label(field))]
    InvalidField { field: &'static str, message: String },
    /// Les dates d'une année académique sont incohérentes.
    #[error(
        "la date de début (`--start`) doit être antérieure ou égale à la date de fin (`--end`)"
    )]
    InvalidDateRange,
    /// Une transition d'état métier n'est pas autorisée.
    #[error("{}", transition_message(entity, from, to))]
    InvalidTransition { entity: &'static str, from: String, to: String },
    /// Une progression est hors de l'intervalle [0, 1] ou non finie.
    #[error("progression invalide : {0}; une valeur finie entre 0 et 1 est attendue")]
    InvalidProgress(f64),
    /// La progression ne peut pas diminuer au cours d'une même tentative.
    #[error("régression de progression interdite : {previous} -> {next}")]
    ProgressRegression { previous: f64, next: f64 },
    /// La limite de tentatives du traitement est atteinte.
    #[error("limite de tentatives atteinte ({attempts}/{maximum})")]
    AttemptsExhausted { attempts: u32, maximum: u32 },
}

/// Nom français, au féminin ou au masculin selon l'usage courant, d'un champ de domaine
/// (`label`, `session.title`...). Un champ inconnu garde sa dernière composante, lisible,
/// sans son préfixe d'entité.
fn field_label(field: &str) -> String {
    let known = match field {
        "label" => "libellé de l'année",
        "timezone" => "fuseau horaire",
        "date" => "date",
        "pages" => "sélection de pages",
        "id" => "identifiant",
        "course.name" => "nom du cours",
        "course.slug" => "dossier du cours",
        "course.status" => "état du cours",
        "session.title" => "titre de la séance",
        "session.status" => "état de la séance",
        "topic.name" => "nom de la notion",
        "topic.slug" => "dossier de la notion",
        "topic.alias" => "alias de la notion",
        "topic.description" => "description de la notion",
        "topic.review_state" => "état de revue de la notion",
        "topic_relation.origin" => "origine de la relation",
        "topic_suggestion.label" => "nom de la notion suggérée",
        "topic_suggestion.reason" => "justification de la suggestion",
        "topic_suggestion.model_run_id" => "run de la suggestion",
        "question.prompt" => "énoncé de la question",
        "question.explanation" => "explication de la question",
        "question.expected_answer" => "réponse attendue",
        "question.type" => "type de la question",
        "question.state" => "état de la question",
        "question.option.key" => "clé d'une option",
        "question.option.text" => "texte d'une option",
        "question.evidence.quote_or_excerpt" => "citation d'une preuve",
        "question_version.state" => "état de la version de question",
        "material.source_kind" => "provenance de la ressource",
        "material.media_kind" => "type de média de la ressource",
        "processing_job.state" => "état du traitement",
        "processing_job.job_type" => "type de traitement",
        "processing_job.target_type" => "cible du traitement",
        "processing_job.stage" => "étape du traitement",
        "processing_job.max_attempts" => "nombre maximal de tentatives",
        "processing_run.state" => "état de l'exécution",
        "processing_run.engine" => "moteur de l'exécution",
        "processing_run.model_id" => "modèle de l'exécution",
        "processing_failure.code" => "code d'échec",
        "review_iteration.state" => "état de la revue",
        "review_iteration.title" => "titre de la revue",
        "review_option.key" => "clé d'un choix de revue",
        "review_option.label" => "libellé d'un choix de revue",
        "review_item.title" => "titre d'un élément de revue",
        "review_item.summary" => "résumé d'un élément de revue",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let last = field.rsplit('.').next().unwrap_or(field).replace('_', " ");
    format!("champ « {last} »")
}

/// Entité à états : démonstratif, nom et genre (le genre accorde les états).
fn entity_phrase(entity: &str) -> (&'static str, String, bool) {
    match entity {
        "processing_job" => ("ce", "traitement".to_owned(), false),
        "processing_run" => ("cette", "exécution".to_owned(), true),
        "question_version" => ("cette", "version de question".to_owned(), true),
        "review_iteration" => ("cette", "revue".to_owned(), true),
        other => ("ce", other.to_owned(), false),
    }
}

/// État tel qu'un utilisateur le lit : les états techniques (`succeeded`, `awaiting_confirmation`)
/// deviennent des mots français accordés, un libellé déjà français passe tel quel.
fn state_label(state: &str, feminine: bool) -> String {
    let (masculine, feminine_form) = match state {
        "queued" => ("en attente", "en attente"),
        "running" | "in_progress" => ("en cours", "en cours"),
        "succeeded" => ("réussi", "réussie"),
        "failed" => ("échoué", "échouée"),
        "cancelled" => ("annulé", "annulée"),
        "interrupted" => ("interrompu", "interrompue"),
        "awaiting_confirmation" => ("en attente de confirmation", "en attente de confirmation"),
        "suspended" => ("suspendu", "suspendue"),
        "completed" => ("terminé", "terminée"),
        "draft" => ("brouillon", "en brouillon"),
        "pending_review" => ("en attente de revue", "en attente de revue"),
        "approved" => ("approuvé", "approuvée"),
        "rejected" => ("rejeté", "rejetée"),
        "archived" => ("archivé", "archivée"),
        other => return other.to_owned(),
    };
    (if feminine { feminine_form } else { masculine }).to_owned()
}

fn transition_message(entity: &str, from: &str, to: &str) -> String {
    let (demonstrative, noun, feminine) = entity_phrase(entity);
    let (from_label, to_label) = (state_label(from, feminine), state_label(to, feminine));
    if to == "cancelled" && matches!(from, "succeeded" | "cancelled" | "completed") {
        let done =
            if from == "cancelled" { from_label } else { state_label("completed", feminine) };
        return format!("{demonstrative} {noun} est déjà {done} : il n'y a rien à annuler");
    }
    format!("{demonstrative} {noun} est « {from_label} » : il ne peut pas passer à « {to_label} »")
}

impl DomainError {
    /// Construit une erreur de validation pour un champ donné.
    pub fn invalid_field(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidField { field, message: message.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::DomainError;

    #[test]
    fn a_field_error_names_the_thing_in_french_not_the_internal_path() {
        let message = DomainError::invalid_field("label", "ne peut pas être vide").to_string();
        assert_eq!(message, "libellé de l'année invalide : ne peut pas être vide");
        let title = DomainError::invalid_field("session.title", "ne peut pas être vide");
        assert!(!title.to_string().contains("session.title"), "{title}");
        let unknown = DomainError::invalid_field("future_entity.some_field", "refusé");
        assert_eq!(unknown.to_string(), "champ « some field » invalide : refusé");
    }

    #[test]
    fn the_date_range_error_names_both_options() {
        let message = DomainError::InvalidDateRange.to_string();
        assert!(message.contains("`--start`") && message.contains("`--end`"), "{message}");
    }

    #[test]
    fn a_finished_job_cannot_be_cancelled_and_says_so_in_french() {
        let message = DomainError::InvalidTransition {
            entity: "processing_job",
            from: "succeeded".to_owned(),
            to: "cancelled".to_owned(),
        }
        .to_string();
        assert_eq!(message, "ce traitement est déjà terminé : il n'y a rien à annuler");
        let other = DomainError::InvalidTransition {
            entity: "review_iteration",
            from: "awaiting_confirmation".to_owned(),
            to: "in_progress".to_owned(),
        }
        .to_string();
        assert_eq!(
            other,
            "cette revue est « en attente de confirmation » : il ne peut pas passer à « en cours »"
        );
        assert!(!other.contains("review_iteration") && !other.contains('_'), "{other}");
    }
}
