use anyhow::Result;
use clap::{Args, Subcommand};
use nemo_app::{QuestionEvidence, QuestionOption, QuestionPayload, QuestionType};
use nemo_domain::TopicId;
use serde::Deserialize;
use std::path::PathBuf;

/// Bornes de `--limit`, les mêmes que celles du service.
const COMPARE_LIMIT_MAX: usize = 2_000;
const LIST_LIMIT_MAX: usize = 500;

fn parse_limit(value: &str, max: usize) -> Result<usize, String> {
    value
        .trim()
        .parse::<usize>()
        .ok()
        .filter(|number| (1..=max).contains(number))
        .ok_or_else(|| format!("--limit doit être un entier compris entre 1 et {max}"))
}

fn parse_compare_limit(value: &str) -> Result<usize, String> {
    parse_limit(value, COMPARE_LIMIT_MAX)
}

fn parse_list_limit(value: &str) -> Result<usize, String> {
    parse_limit(value, LIST_LIMIT_MAX)
}

#[derive(Debug, Subcommand)]
pub(crate) enum QuestionsCommand {
    /// Génère des questions brouillon depuis les éléments approuvés d'un digest.
    Generate(QuestionGenerateArgs),
    /// Crée une question en brouillon depuis un fichier JSON validé ou affiche un exemple.
    New(QuestionCreateArgs),
    /// Liste les questions du cours courant ou de --course.
    List(QuestionListArgs),
    /// Signale les doublons exacts ou formulations similaires sans suppression.
    Compare {
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
        /// Nombre maximal de questions comparées (1 à 2000)
        #[arg(long, default_value_t = 500, value_parser = parse_compare_limit)]
        limit: usize,
    },
    /// Accumule les questions validées sur plusieurs runs d'une séance en conservant la provenance.
    Accumulate {
        /// Référence de séance ; sinon contexte courant ou séance unique du contexte
        #[arg(long)]
        session: Option<String>,
        /// Run à inclure (préfixe d'identifiant) ; option répétable ; absent, tous les runs de la séance
        #[arg(long = "run")]
        runs: Vec<String>,
    },
    /// Affiche une question et toutes ses versions.
    Show {
        /// Question : identifiant complet ou court
        reference: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Liste les versions immuables d'une question.
    Versions {
        /// Question : identifiant complet ou court
        reference: String,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
    /// Crée une nouvelle version brouillon ou affiche un exemple de fichier.
    Revise(QuestionReviseArgs),
    /// Archive une ou plusieurs questions et toutes leurs versions sans les supprimer.
    Archive {
        /// Questions : identifiant complet ou court
        #[arg(value_name = "QUESTION", required = true, num_args = 1..)]
        references: Vec<String>,
        /// Cours cible ; sinon cours courant ou cours unique de l'année active
        #[arg(long)]
        course: Option<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct QuestionCreateArgs {
    /// Fichier JSON UTF-8 décrivant le contenu de la question (requis sauf avec --example).
    #[arg(long, required_unless_present = "example")]
    pub(crate) input: Option<PathBuf>,
    /// Affiche des exemples valides pour chaque type de question.
    #[arg(long)]
    pub(crate) example: bool,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionGenerateArgs {
    /// Run digest dont les éléments approuvés serviront de base.
    #[arg(long)]
    pub(crate) run: String,
    /// Topics acceptés à utiliser ; sinon ceux acceptés pour la séance du run.
    #[arg(long = "topic", action = clap::ArgAction::Append)]
    pub(crate) topics: Vec<String>,
    /// Profil fournisseur ; défaut : fournisseur `text_generation` sélectionné.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle du profil pour cette génération uniquement.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Nombre maximal de questions candidates ; défaut global Nemo.
    #[arg(long, value_parser = parse_max_questions)]
    pub(crate) max_questions: Option<usize>,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
    /// Recalcule même si les entrées sont identiques ; les énoncés déjà présents ne sont
    /// pas recréés.
    #[arg(long)]
    pub(crate) recompute: bool,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionReviseArgs {
    /// Référence de la question (requise sauf avec --example).
    #[arg(required_unless_present = "example")]
    pub(crate) reference: Option<String>,
    /// Fichier JSON UTF-8 contenant le nouveau contenu complet (requis sauf avec --example).
    #[arg(long, required_unless_present = "example")]
    pub(crate) input: Option<PathBuf>,
    /// Affiche des exemples valides pour chaque type de question.
    #[arg(long)]
    pub(crate) example: bool,
    /// Cours propriétaire ; à défaut, cours courant ou cours unique du contexte.
    #[arg(long)]
    pub(crate) course: Option<String>,
}

#[derive(Debug, Args)]
pub(crate) struct QuestionListArgs {
    /// Cours cible ; sinon cours courant ou cours unique de l'année active
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// draft, active, disabled ou archived.
    #[arg(long, value_parser = super::values::question_state())]
    pub(crate) state: Option<String>,
    /// Nombre maximal de questions (1 à 500).
    #[arg(
        long,
        default_value_t = nemo_config::defaults().cli.question_list_limit,
        value_parser = parse_list_limit
    )]
    pub(crate) limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionInputFile {
    pub(crate) question_type: QuestionType,
    pub(crate) prompt: String,
    pub(crate) options: Vec<QuestionOption>,
    pub(crate) explanation: String,
    pub(crate) topic_ids: Vec<TopicId>,
    pub(crate) evidence: Vec<QuestionEvidence>,
}

impl QuestionInputFile {
    pub(crate) fn into_payload(self) -> Result<QuestionPayload> {
        Ok(QuestionPayload::new(
            self.question_type,
            self.prompt,
            self.options,
            self.explanation,
            self.topic_ids,
            self.evidence,
        )?)
    }
}

/// Plafond de `--max-questions`, refusé avant tout démarrage plutôt que par le moteur.
fn parse_max_questions(value: &str) -> Result<usize, String> {
    let maximum = nemo_config::MAX_QUESTION_GENERATION_COUNT;
    value
        .parse::<usize>()
        .ok()
        .filter(|count| (1..=maximum).contains(count))
        .ok_or_else(|| format!("--max-questions doit être un entier compris entre 1 et {maximum}"))
}

#[cfg(test)]
mod tests {
    use super::parse_max_questions;

    #[test]
    fn max_questions_is_checked_when_parsing_the_arguments() {
        assert_eq!(parse_max_questions("1"), Ok(1));
        assert_eq!(parse_max_questions("500"), Ok(500));
        for bad in ["0", "501", "9999", "-1", "x"] {
            let message = parse_max_questions(bad).err().unwrap_or_default();
            assert!(message.contains("entre 1 et 500"), "{message}");
        }
    }
}
