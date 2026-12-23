use nemo_domain::DomainError;
use thiserror::Error;

/// Erreur normalisée exposée par les ports applicatifs.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    Domain(#[from] DomainError),
    #[error("{}", not_found_message(entity, reference))]
    NotFound { entity: &'static str, reference: String },
    #[error("{}", ambiguity_message(reference, matches))]
    AmbiguousReference { reference: String, matches: Vec<String> },
    /// État incompatible avec l'opération (déjà fait, déjà pris, plus possible). Sert aussi de
    /// classe aux préconditions non remplies (modèle absent, ressource manquante) : le message
    /// est une phrase complète qui nomme la commande qui résout, affichée telle quelle, sans
    /// catégorie ajoutée devant. La variante reste utile à la classification (HTTP, `code`).
    #[error("{0}")]
    Conflict(String),
    /// Argument ou fichier fourni invalide : rien ne contredit l'état du vault, la demande
    /// elle-même est à corriger. Le message est affiché tel quel, sans préfixe.
    #[error("{0}")]
    InvalidArgument(String),
    #[error("erreur de persistance : {0}")]
    Persistence(String),
    #[error("composant externe `{component}` pendant `{operation}` : {message}")]
    External { component: &'static str, operation: &'static str, message: String },
}

/// Résultat normalisé des ports.
pub type CoreResult<T> = Result<T, CoreError>;

/// Référence nommée par l'erreur d'ambiguïté quand le cours vient du contexte.
pub const CURRENT_COURSE_REFERENCE: &str = "cours courant";
/// Référence nommée par l'erreur d'ambiguïté quand la séance vient du contexte.
pub const CURRENT_SESSION_REFERENCE: &str = "séance dans le contexte courant";

/// Entités dont l'erreur « introuvable » n'a pas de commande de listage, avec la raison :
/// la référence est un fichier ou un dossier donné à la main, une valeur interne que
/// l'utilisateur ne saisit jamais, ou un état incohérent du vault que seule une réparation
/// corrige. `every_not_found_entity_names_its_listing_command_or_is_exempt` garde l'ensemble.
#[cfg(test)]
const UNLISTED_ENTITIES: &[&str] = &[
    // Fichiers et dossiers fournis par l'utilisateur.
    "package",
    "dossier de destination",
    "périphérique d'entrée audio",
    // Identifiants lus dans les fichiers du vault, jamais saisis.
    "plan de quiz",
    "paquet digest",
    "élément de digest",
    "élément de revue",
    "run de transcription",
    "run de normalisation audio réussi",
    "run digest précédent réussi",
    "run digest reprenable",
    "processing_run",
    "review_iteration",
    "question_version",
    "itération de revue courante",
    "itération de revue confirmée",
    "sélection récente",
    "capture récupérable",
    "transcription",
    "dérivation audio normalisée",
    "matériel de transcription",
    "matériel du job de transcription",
    "version de question en attente de revue",
    "question éligible",
    "ressource de preuve",
    "relation de notions",
    "alias de la notion",
    "association ressource-séance",
    "association topic-séance",
    "association topic-ressource",
    "cours cible",
    "cours de la séance",
    "cours du quiz",
    "cours du topic",
    "cours propriétaire de la ressource audio",
    "opération IA de test",
];

/// Phrase qui nomme la commande listant les candidats d'une entité introuvable, quand la
/// référence vient de l'utilisateur et qu'une liste existe.
fn list_command(entity: &str) -> Option<&'static str> {
    Some(match entity {
        "année académique" | "année académique active" => {
            "`nemo year list` montre les existants"
        }
        "cours" | "cours courant" => "`nemo course list` montre les existants",
        "séance" | "séance cible" | "séance courante" => {
            "`nemo session list` montre les existants"
        }
        "cours ou séance" => "`nemo course list` et `nemo session list` montrent les existants",
        "ressource" => "`nemo doc list` montre les existants",
        "topic" | "topic source" | "topic cible" | "topic parent" | "topic accepté"
        | "topic de relation" | "topic de question" => "`nemo topics list` montre les existants",
        "suggestion topic" | "suggestion topic en attente" => {
            "`nemo topics suggestions` montre les existantes"
        }
        "question" | "question version" | "version de question" => {
            "`nemo questions list` montre les existantes"
        }
        "session de quiz" => "`nemo quiz sessions` montre les existantes",
        "opération IA" => "`nemo ai list` montre les existantes",
        "job" | "processing_job" => "`nemo jobs list` montre les existants",
        "plan d'import" => "`nemo import list` montre les plans enregistrés",
        "run" | "run digest" | "run digest dans cette séance" | "tentative digest" => {
            "`nemo digest runs list` montre les existants"
        }
        _ => return None,
    })
}

/// « X introuvable : réf », suivi de la commande qui liste les candidats quand il y en a une.
/// Une référence qui porte déjà sa propre commande (« utilise `nemo context use` ») n'est pas
/// doublée.
fn not_found_message(entity: &str, reference: &str) -> String {
    match list_command(entity) {
        Some(_) if reference.contains("`nemo ") => format!("{entity} introuvable : {reference}"),
        Some(sentence) => format!("{entity} introuvable : {reference} ; {sentence}"),
        None => format!("{entity} introuvable : {reference}"),
    }
}

/// Message d'une référence ambiguë : un candidat par ligne, puis la commande ou
/// l'option qui lève l'ambiguïté selon l'origine de la référence.
fn ambiguity_message(reference: &str, matches: &[String]) -> String {
    let candidates =
        matches.iter().map(|candidate| format!("\n  - {candidate}")).collect::<String>();
    let fix = match reference {
        CURRENT_COURSE_REFERENCE => {
            "choisis le cours avec `nemo context use <cours>` ou donne sa référence à la commande (argument ou option --course, selon la commande)"
        }
        CURRENT_SESSION_REFERENCE => {
            "choisis la séance avec `nemo context use <séance>` ou donne sa référence à la commande (argument ou option --session, selon la commande)"
        }
        _ => "reprends la référence courte d'un des candidats, ou allonge la référence saisie",
    };
    format!("référence ambiguë `{reference}` ; candidats :{candidates}\n{fix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ambiguous_context_course_lists_candidates_and_names_the_fix() {
        let message = CoreError::AmbiguousReference {
            reference: CURRENT_COURSE_REFERENCE.to_owned(),
            matches: vec!["Algèbre (01a2)".to_owned(), "Analyse (01a3)".to_owned()],
        }
        .to_string();
        assert!(message.contains("\n  - Algèbre (01a2)\n  - Analyse (01a3)\n"), "{message}");
        assert!(message.contains("nemo context use <cours>"), "{message}");
        assert!(!message.contains("<réf>"), "{message}");
        assert!(message.contains("donne sa référence à la commande"), "{message}");
        assert!(!message.contains('"') && !message.contains('['), "{message}");
    }

    #[test]
    fn an_ambiguous_context_session_does_not_advise_an_option_most_commands_lack() {
        let message = CoreError::AmbiguousReference {
            reference: CURRENT_SESSION_REFERENCE.to_owned(),
            matches: vec!["Séance 1 (01a2)".to_owned(), "Séance 2 (01a3)".to_owned()],
        }
        .to_string();
        assert!(message.contains("nemo context use <séance>"), "{message}");
        assert!(!message.contains("passe `--session"), "{message}");
        assert!(message.contains("argument ou option --session"), "{message}");
    }

    #[test]
    fn a_missing_entity_names_the_command_that_lists_the_candidates() {
        let message =
            CoreError::NotFound { entity: "année académique", reference: "zz".to_owned() }
                .to_string();
        assert_eq!(
            message,
            "année académique introuvable : zz ; `nemo year list` montre les existants"
        );
        let unlisted =
            CoreError::NotFound { entity: "package", reference: "p".to_owned() }.to_string();
        assert_eq!(unlisted, "package introuvable : p");
    }

    #[test]
    fn a_missing_context_target_names_the_listing_command() {
        let message =
            CoreError::NotFound { entity: "cours ou séance", reference: "Zzz".to_owned() }
                .to_string();
        assert!(message.contains("`nemo course list`"), "{message}");
        assert!(message.contains("`nemo session list`"), "{message}");
        let own = CoreError::NotFound {
            entity: "cours courant",
            reference: "utilise `nemo context use <cours>`".to_owned(),
        }
        .to_string();
        assert_eq!(own, "cours courant introuvable : utilise `nemo context use <cours>`");
    }

    /// Toute entité `NotFound` écrite dans le code nomme sa commande de listage, ou figure dans
    /// `UNLISTED_ENTITIES` : une nouvelle entité ne peut plus dériver sans que ce choix soit fait.
    #[test]
    fn every_not_found_entity_names_its_listing_command_or_is_exempt() {
        fn collect(directory: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
            let Ok(entries) = std::fs::read_dir(directory) else { return };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let mut rest = text.as_str();
                    while let Some(index) = rest.find("entity: \"") {
                        rest = &rest[index + "entity: \"".len()..];
                        if let Some(end) = rest.find('"') {
                            found.insert(rest[..end].to_owned());
                        }
                    }
                }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut found = std::collections::BTreeSet::new();
        for member in std::fs::read_dir(&crates).into_iter().flatten().flatten() {
            collect(&member.path().join("src"), &mut found);
        }
        assert!(found.contains("cours"), "le parcours du code ne trouve plus rien");
        let missing: Vec<_> = found
            .iter()
            .filter(|entity| {
                list_command(entity).is_none() && !UNLISTED_ENTITIES.contains(&entity.as_str())
            })
            .collect();
        assert!(missing.is_empty(), "entités sans commande de listage ni exemption : {missing:?}");
        for entity in UNLISTED_ENTITIES {
            assert!(list_command(entity).is_none(), "{entity} est listée et exemptée à la fois");
        }
    }

    #[test]
    fn an_invalid_argument_carries_no_conflict_prefix() {
        let message =
            CoreError::InvalidArgument("référence de job invalide".to_owned()).to_string();
        assert_eq!(message, "référence de job invalide");
        assert_eq!(CoreError::Conflict("déjà fait".to_owned()).to_string(), "déjà fait");
    }

    #[test]
    fn an_ambiguous_explicit_reference_points_to_the_short_reference() {
        let message = CoreError::AmbiguousReference {
            reference: "01a2".to_owned(),
            matches: vec!["a".to_owned(), "b".to_owned()],
        }
        .to_string();
        assert!(message.contains("référence courte d'un des candidats"), "{message}");
    }
}
