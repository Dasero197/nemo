use anyhow::Result;
use clap::{Args, Subcommand};
use nemo_app::{QuestionEvidence, QuestionOption, QuestionPayload, QuestionType};
use nemo_domain::TopicId;
use serde::Deserialize;
use std::path::PathBuf;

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
        #[arg(long)]
        course: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
    /// Accumule les questions validées sur plusieurs runs d'une séance en conservant la provenance.
    Accumulate {
        #[arg(long)]
        session: Option<String>,
        #[arg(long = "run")]
        runs: Vec<String>,
    },
    /// Affiche une question et toutes ses versions.
    Show {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Liste les versions immuables d'une question.
    Versions {
        reference: String,
        #[arg(long)]
        course: Option<String>,
    },
    /// Crée une nouvelle version brouillon ou affiche un exemple de fichier.
    Revise(QuestionReviseArgs),
    /// Archive une question et toutes ses versions sans les supprimer.
    Archive {
        reference: String,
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
    /// Profil fournisseur ; défaut : fournisseur sélectionné pour les digests.
    #[arg(long)]
    pub(crate) provider: Option<String>,
    /// Modèle du profil pour cette génération uniquement.
    #[arg(long)]
    pub(crate) model: Option<String>,
    /// Nombre maximal de questions candidates ; défaut global Nemo.
    #[arg(long)]
    pub(crate) max_questions: Option<usize>,
    /// Désactive les fournisseurs alternatifs ; les tentatives du profil principal restent actives.
    #[arg(long = "no-fallback", visible_alias = "primary-only")]
    pub(crate) no_fallback: bool,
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
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// draft, active, disabled ou archived.
    #[arg(long)]
    pub(crate) state: Option<String>,
    /// Nombre maximal de questions (1 à 500).
    #[arg(long, default_value_t = nemo_config::defaults().cli.question_list_limit)]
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
