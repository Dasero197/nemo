use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{CoreError, CoreResult, ExecutionProgress, ProgressCallback};
use nemo_domain::{CourseTranscriptionProfile, MAX_LEXICON_TERM_CHARS};

/// Options portables d'une transcription ASR.
///
/// Le prompt et les termes du lexique sont persistés avec le run pour rendre
/// le contexte de reconnaissance reproductible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptionOptions {
    /// Langue globale de repli (`auto` laisse Whisper détecter la langue).
    pub language: String,
    /// Langue explicitement demandée pour cette exécution ; elle prévaut sur le cours.
    #[serde(default)]
    pub language_override: Option<String>,
    /// Remplace le prompt permanent du cours au lieu de le compléter.
    #[serde(default)]
    pub replace_initial_prompt: bool,
    /// Remplace le lexique permanent du cours au lieu de le compléter.
    #[serde(default)]
    pub replace_lexicon: bool,
    /// Nombre de threads CPU demandés au moteur.
    pub threads: usize,
    /// Contexte libre facultatif transmis comme prompt initial au moteur.
    pub initial_prompt: Option<String>,
    /// Noms propres, acronymes et termes techniques facultatifs.
    pub lexicon_terms: Vec<String>,
}

const MAX_INITIAL_PROMPT_CHARS: usize = 400;
const MAX_LEXICON_TERMS: usize = 32;

impl TranscriptionOptions {
    /// Valide et normalise les options avant tout appel à un moteur externe.
    pub fn validate(self) -> CoreResult<Self> {
        let language = self.language.trim().to_ascii_lowercase();
        validate_language(&language)?;
        let language_override = self
            .language_override
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty());
        if let Some(language) = language_override.as_deref() {
            validate_language(language)?;
        }
        if !(1..=64).contains(&self.threads) {
            return Err(CoreError::InvalidArgument(
                "le nombre de threads ASR doit être compris entre 1 et 64".to_owned(),
            ));
        }

        let initial_prompt = self
            .initial_prompt
            .map(|prompt| {
                if prompt
                    .chars()
                    .any(|character| character.is_control() && !character.is_whitespace())
                {
                    return Err(CoreError::InvalidArgument(
                        "le prompt contient un caractère de contrôle interdit".to_owned(),
                    ));
                }
                Ok(prompt.split_whitespace().collect::<Vec<_>>().join(" "))
            })
            .transpose()?
            .filter(|prompt| !prompt.is_empty());
        let mut lexicon_terms = Vec::new();
        let mut seen_terms = HashSet::new();
        for term in self.lexicon_terms {
            if term.chars().any(|character| character.is_control() && !character.is_whitespace()) {
                return Err(CoreError::InvalidArgument(
                    "le lexique contient un caractère de contrôle interdit".to_owned(),
                ));
            }
            // Même nettoyage que la lecture d'un fichier de lexique : invisibles
            // retirés, termes sans caractère alphanumérique ignorés.
            let term = nemo_domain::clean_lexicon_term(&term);
            if !nemo_domain::is_usable_lexicon_term(&term) {
                continue;
            }
            if term.chars().count() > MAX_LEXICON_TERM_CHARS {
                return Err(CoreError::InvalidArgument(format!(
                    "un terme du lexique dépasse {MAX_LEXICON_TERM_CHARS} caractères"
                )));
            }
            if seen_terms.insert(nemo_domain::lexicon_key(&term)) {
                lexicon_terms.push(term);
            }
        }
        if lexicon_terms.len() > MAX_LEXICON_TERMS {
            return Err(CoreError::InvalidArgument(format!(
                "le lexique contient plus de {MAX_LEXICON_TERMS} termes distincts"
            )));
        }

        let options = Self {
            language,
            language_override,
            replace_initial_prompt: self.replace_initial_prompt,
            replace_lexicon: self.replace_lexicon,
            threads: self.threads,
            initial_prompt,
            lexicon_terms,
        };
        if options
            .effective_prompt()
            .is_some_and(|prompt| prompt.chars().count() > MAX_INITIAL_PROMPT_CHARS)
        {
            return Err(CoreError::InvalidArgument(format!(
                "le prompt Whisper dépasse la limite prudente de {MAX_INITIAL_PROMPT_CHARS} caractères ; réduis le prompt ou le nombre de termes du lexique"
            )));
        }
        Ok(options)
    }

    /// Résout les options d'une exécution avec le profil de son cours propriétaire.
    ///
    /// La priorité de langue est : option explicite de l'exécution, profil du cours,
    /// puis langue globale déjà portée par `self`. Whisper.cpp reçoit toujours un
    /// seul code de langue. Le prompt et le lexique du cours sont complétés par
    /// défaut, ou remplacés individuellement lorsque l'option correspondante est activée.
    pub fn resolve_for_course(mut self, profile: &CourseTranscriptionProfile) -> CoreResult<Self> {
        let profile = profile
            .clone()
            .validate()
            .map_err(|error| CoreError::InvalidArgument(error.to_string()))?;
        self.language = self.language_override.take().or(profile.language).unwrap_or(self.language);

        if !self.replace_initial_prompt {
            self.initial_prompt = merge_prompt(profile.initial_prompt, self.initial_prompt.take());
        }
        if !self.replace_lexicon {
            let mut terms = profile.lexicon_terms;
            terms.extend(self.lexicon_terms);
            self.lexicon_terms = terms;
        }
        self.replace_initial_prompt = false;
        self.replace_lexicon = false;
        self.validate()
    }

    /// Construit le prompt exact transmis au moteur, à partir du contexte libre
    /// et des termes du lexique. Les termes restent des indices, pas des corrections forcées.
    #[must_use]
    pub fn effective_prompt(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(prompt) =
            self.initial_prompt.as_deref().map(str::trim).filter(|value| !value.is_empty())
        {
            parts.push(prompt.to_owned());
        }
        if !self.lexicon_terms.is_empty() {
            parts.push(format!(
                "Noms propres et termes techniques : {}",
                self.lexicon_terms.join(", "),
            ));
        }
        if parts.is_empty() { None } else { Some(parts.join(". ")) }
    }
}

fn validate_language(language: &str) -> CoreResult<()> {
    if language != "auto"
        && (!(2..=3).contains(&language.len())
            || !language.bytes().all(|byte| byte.is_ascii_alphabetic()))
    {
        return Err(CoreError::InvalidArgument(
            "la langue doit être `auto` ou un code ISO de deux ou trois lettres".to_owned(),
        ));
    }
    Ok(())
}

fn merge_prompt(course: Option<String>, execution: Option<String>) -> Option<String> {
    let course = course.filter(|value| !value.trim().is_empty());
    let execution = execution.filter(|value| !value.trim().is_empty());
    match (course, execution) {
        (Some(course), Some(execution)) => Some(format!("{course}. {execution}")),
        (Some(course), None) => Some(course),
        (None, Some(execution)) => Some(execution),
        (None, None) => None,
    }
}

impl Default for TranscriptionOptions {
    fn default() -> Self {
        let defaults = &nemo_config::defaults().transcription;
        Self {
            language: defaults.language.clone(),
            language_override: None,
            replace_initial_prompt: false,
            replace_lexicon: false,
            threads: defaults.threads,
            initial_prompt: None,
            lexicon_terms: Vec::new(),
        }
    }
}

/// Segment de transcription avec horodatage relatif à l'audio source normalisé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptionSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub speaker_label: Option<String>,
    pub confidence: Option<f32>,
}

/// Anomalie récupérable détectée dans la sortie d'un moteur ASR.
///
/// Les données sources restent dans le JSON brut du moteur. Cette vue bornée
/// expose suffisamment de contexte pour permettre une révision humaine sans
/// transformer une anomalie locale en échec de toute la transcription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranscriptionDiagnostic {
    /// Code stable destiné aux outils et aux tests.
    pub code: String,
    /// Position du segment dans le tableau Whisper (base 1), ou 0 pour un diagnostic global.
    pub source_segment_index: usize,
    /// Dernier segment concerné pour les anomalies portant sur une séquence.
    pub source_segment_end_index: Option<usize>,
    /// Début brut lorsqu'il a pu être lu.
    pub start_ms: Option<u64>,
    /// Fin brute lorsqu'elle a pu être lue.
    pub end_ms: Option<u64>,
    /// Texte d'origine, lorsqu'il a pu être lu (tronqué à 2 000 caractères par le parseur).
    pub text: Option<String>,
    /// Explication lisible de l'anomalie.
    pub message: String,
    /// Sort du segment ; absent pour un diagnostic global et dans les
    /// transcripts antérieurs au nettoyage versionné.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disposition: Option<SegmentDisposition>,
}

/// Sort d'un segment signalé par un diagnostic : il décide de l'entrée de
/// quarantaine et de sa décision proposée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SegmentDisposition {
    /// Segment incohérent en lui-même (texte, horodatage, ordre) : hors du
    /// transcript, réintégrable une fois corrigé.
    Isolated,
    /// Défaut avéré retiré du transcript : son rejet est proposé.
    RemovedArtifact,
    /// Défaut probable retiré du transcript : il attend une décision.
    RemovedPendingReview,
    /// Répétitions retirées d'un segment conservé : positions, en caractères,
    /// du texte retiré dans le texte source du segment sans ses espaces de bord.
    TrimmedRepetition { start_char: usize, end_char: usize },
    /// Défaut probable laissé dans le transcript, seulement signalé.
    Flagged,
}

/// Bilan du nettoyage automatique d'une transcription.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranscriptCleanupReport {
    /// Politique appliquée, consignée avec chaque run.
    pub policy: String,
    /// Parole transcrite avant nettoyage : somme des durées des segments.
    pub transcribed_speech_ms: u64,
    /// Boucles ramenées à une occurrence dans un segment conservé.
    pub loops_shortened: usize,
    /// Copies consécutives d'un segment retirées (la première reste).
    pub copies_removed: usize,
    /// Segments retirés qui attendent une décision.
    pub pending_decision: usize,
    /// Défauts probables laissés dans le transcript et seulement signalés.
    pub flagged: usize,
    /// Durée des segments retirés du transcript.
    pub removed_duration_ms: u64,
    /// Trop de défauts probables : aucun n'a été retiré.
    pub suspended: bool,
    /// La langue retenue paraît fausse : aucun segment n'a été retiré pour
    /// son écriture.
    pub suspect_language: bool,
}

impl TranscriptCleanupReport {
    /// Vrai quand le nettoyage n'a rien changé ni rien signalé.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.loops_shortened == 0
            && self.copies_removed == 0
            && self.pending_decision == 0
            && self.flagged == 0
            && !self.suspended
            && !self.suspect_language
    }
}

/// Résultat ASR indépendant du format de sortie de Whisper.cpp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TranscriptionOutput {
    pub detected_language: Option<String>,
    pub segments: Vec<TranscriptionSegment>,
    /// Avertissements et segments mis en quarantaine ; le JSON brut reste la preuve complète.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<TranscriptionDiagnostic>,
}

impl TranscriptionOutput {
    /// Vérifie les invariants canoniques avant adoption, édition et persistance.
    pub fn validate(&self) -> CoreResult<()> {
        if self.segments.len() > 250_000 {
            return Err(CoreError::Conflict(
                "la transcription contient trop de segments".to_owned(),
            ));
        }
        if let Some(language) = &self.detected_language {
            let language = language.trim();
            if !(2..=3).contains(&language.len())
                || !language.bytes().all(|byte| byte.is_ascii_alphabetic())
            {
                return Err(CoreError::Conflict(
                    "le moteur a retourné un code de langue invalide".to_owned(),
                ));
            }
        }
        let mut previous_start = 0_u64;
        for (index, segment) in self.segments.iter().enumerate() {
            if segment.start_ms >= segment.end_ms {
                return Err(CoreError::Conflict(format!(
                    "horodatage invalide pour le segment {}",
                    index + 1
                )));
            }
            if index > 0 && segment.start_ms < previous_start {
                return Err(CoreError::Conflict(
                    "les segments de transcription ne sont pas chronologiques".to_owned(),
                ));
            }
            if segment.text.trim().is_empty() {
                return Err(CoreError::Conflict(format!(
                    "le texte du segment {} est vide",
                    index + 1
                )));
            }
            if segment
                .text
                .chars()
                .any(|character| character.is_control() && !character.is_whitespace())
            {
                return Err(CoreError::Conflict(format!(
                    "le texte du segment {} contient un caractère de contrôle interdit",
                    index + 1
                )));
            }
            if segment
                .speaker_label
                .as_deref()
                .is_some_and(|label| label.chars().any(char::is_control))
            {
                return Err(CoreError::Conflict(format!(
                    concat!(
                        "le libellé d'intervenant du segment {} contient un ",
                        "caractère de contrôle interdit"
                    ),
                    index + 1
                )));
            }
            if segment
                .confidence
                .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
            {
                return Err(CoreError::Conflict(format!(
                    "confiance invalide pour le segment {}",
                    index + 1
                )));
            }
            previous_start = segment.start_ms;
        }
        Ok(())
    }
}

/// Modèle distant qu'utilise un moteur sans artefact local : profil
/// fournisseur, type de fournisseur et modèle déclarés par la configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteModelIdentity {
    pub profile_id: String,
    pub provider_kind: String,
    pub model: String,
}

/// Fichier épinglé qu'un moteur lit à côté de son modèle Whisper (le modèle VAD
/// de whisper.cpp), vérifié au préflight puis consigné avec chaque run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuxiliaryFile {
    /// Identifiant du catalogue ASR (`silero-vad`).
    pub id: String,
    pub revision: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub path: PathBuf,
}

/// Comment le prompt du cours (contexte libre et lexique) atteint le modèle
/// pendant un run. Consigné avec chaque run : la récupération et la détection
/// des échos du prompt lisent cette valeur au lieu de la redéduire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDelivery {
    /// Le modèle ne le reçoit pas : pas de prompt, moteur distant (qui ne
    /// reçoit que le lexique, comme vocabulaire), ou whisper.cpp sans contexte
    /// textuel.
    NotSent,
    /// Seule la première fenêtre de 30 secondes de parole le reçoit.
    FirstWindowOnly,
    /// Les premières fenêtres le reçoivent, jusqu'à ce que le texte déjà
    /// transcrit prenne sa place dans le contexte du modèle.
    UntilDisplaced,
}

impl PromptDelivery {
    /// Prompt que le modèle a reçu, seul à pouvoir être recopié par lui.
    #[must_use]
    pub fn submitted(self, prompt: Option<&str>) -> Option<&str> {
        prompt.filter(|_| self != Self::NotSent)
    }

    /// Libellé court pour l'utilisateur.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NotSent => "non transmis au modèle",
            Self::FirstWindowOnly => "appliqué à la première fenêtre de 30 s",
            Self::UntilDisplaced => "appliqué aux premières fenêtres",
        }
    }
}

/// Ce qu'un moteur fera de ces options : comment le prompt atteint le modèle
/// et, pour un moteur en ligne de commande, les arguments exacts, chemins
/// remplacés par des repères (`<audio>`, `<modèle>`…).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInvocation {
    pub prompt_delivery: PromptDelivery,
    pub arguments: Option<Vec<String>>,
}

/// Port ASR ; aucun type, chemin de modèle ou format JSON Whisper ne fuit dans le domaine.
pub trait TranscriptionEngine: Send + Sync {
    /// Version du moteur effectivement exécuté.
    fn version(&self) -> CoreResult<String>;

    /// Modèle distant du moteur, résolu sans appel réseau ; `None` pour un
    /// moteur qui exécute un modèle local.
    fn remote_model(&self) -> CoreResult<Option<RemoteModelIdentity>> {
        Ok(None)
    }

    /// Variante observable du contrôle de version du moteur externe.
    fn version_with_progress(&self, progress: &mut ProgressCallback<'_>) -> CoreResult<String> {
        progress(ExecutionProgress::activity(
            "Vérification de la version du moteur de transcription ASR",
        ));
        let version = self.version()?;
        progress(ExecutionProgress::activity("Version du moteur de transcription ASR vérifiée"));
        Ok(version)
    }

    /// Vérifie, avant toute transformation audio, ce que les options propres au
    /// moteur exigent en plus du modèle Whisper (par exemple un modèle VAD
    /// installé à part), et retourne ces fichiers vérifiés : l'application les
    /// verrouille, les consigne dans le run et les revérifie après lui. Sans
    /// exigence de ce type, la liste est vide.
    fn preflight_engine_options(
        &self,
        _engine_options: &serde_json::Value,
        _progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<Vec<AuxiliaryFile>> {
        Ok(Vec::new())
    }

    /// Ce que le moteur fera de ces options, sans rien exécuter ; consigné
    /// dans le run avant la transcription. Par défaut, aucun prompt n'est
    /// transmis et aucun argument n'est connu.
    fn invocation(
        &self,
        _options: &TranscriptionOptions,
        _engine_options: &serde_json::Value,
    ) -> CoreResult<EngineInvocation> {
        Ok(EngineInvocation { prompt_delivery: PromptDelivery::NotSent, arguments: None })
    }

    /// Transcrit un WAV PCM normalisé et écrit la sortie brute du moteur dans `output_json`.
    /// La destination doit être un nouveau fichier `.json` dans un dossier existant.
    fn transcribe(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
    ) -> CoreResult<TranscriptionOutput>;

    /// Variante observable. Les adaptateurs qui exposent un pourcentage natif
    /// le transmettent ; le fallback garantit au minimum les états début/fin.
    fn transcribe_with_progress(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        progress(ExecutionProgress::activity("Démarrage du moteur de transcription"));
        let result = self.transcribe(input_audio, model_path, output_json, options)?;
        progress(ExecutionProgress::activity("Transcription terminée"));
        Ok(result)
    }

    /// Transcrit avec les options propres au moteur, déjà validées par le profil technique.
    ///
    /// Le JSON reste opaque pour le domaine : seul l'adaptateur du moteur sélectionné
    /// interprète ses clés. L'implémentation par défaut préserve les adaptateurs tiers
    /// existants ; les moteurs Nemo natifs remplacent cette méthode pour appliquer le profil.
    fn transcribe_with_engine_options(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        _engine_options: &serde_json::Value,
    ) -> CoreResult<TranscriptionOutput> {
        self.transcribe(input_audio, model_path, output_json, options)
    }

    /// Variante observable de [`Self::transcribe_with_engine_options`].
    fn transcribe_with_engine_options_and_progress(
        &self,
        input_audio: &Path,
        model_path: &Path,
        output_json: &Path,
        options: TranscriptionOptions,
        _engine_options: &serde_json::Value,
        progress: &mut ProgressCallback<'_>,
    ) -> CoreResult<TranscriptionOutput> {
        self.transcribe_with_progress(input_audio, model_path, output_json, options, progress)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{
        CourseTranscriptionProfile, TranscriptionEngine, TranscriptionOptions, TranscriptionOutput,
        TranscriptionSegment,
    };
    use crate::{CoreResult, ExecutionProgress};

    struct FakeTranscriptionEngine;

    impl TranscriptionEngine for FakeTranscriptionEngine {
        fn version(&self) -> CoreResult<String> {
            Ok("fake-asr 1.0".to_owned())
        }

        fn transcribe(
            &self,
            _input_audio: &Path,
            _model_path: &Path,
            _output_json: &Path,
            _options: TranscriptionOptions,
        ) -> CoreResult<TranscriptionOutput> {
            Ok(TranscriptionOutput {
                detected_language: Some("fr".to_owned()),
                segments: Vec::new(),
                diagnostics: Vec::new(),
            })
        }
    }

    #[test]
    fn lexicon_terms_follow_the_shared_cleaning_rule() -> CoreResult<()> {
        let options = TranscriptionOptions {
            lexicon_terms: vec![
                "\u{feff}Réseau\u{200b} de neurones".to_owned(),
                "réseau de neurones".to_owned(),
                "---".to_owned(),
                "\u{200b}".to_owned(),
                "terme\u{202e}caché".to_owned(),
                "NoSQL".to_owned(),
            ],
            ..TranscriptionOptions::default()
        }
        .validate()?;
        assert_eq!(options.lexicon_terms, ["Réseau de neurones", "termecaché", "NoSQL"]);
        let forms = TranscriptionOptions {
            lexicon_terms: vec!["ﬂux".to_owned(), "Ｆlux".to_owned(), "flux".to_owned()],
            ..TranscriptionOptions::default()
        }
        .validate()?;
        assert_eq!(forms.lexicon_terms, ["ﬂux"]);
        Ok(())
    }

    #[test]
    fn fallback_transcription_reports_activity_without_inventing_percentages() {
        let mut events = Vec::<ExecutionProgress>::new();
        let result = {
            let mut callback = |event| events.push(event);
            FakeTranscriptionEngine.transcribe_with_progress(
                Path::new("input.wav"),
                Path::new("model.bin"),
                Path::new("output.json"),
                TranscriptionOptions::default(),
                &mut callback,
            )
        };
        assert!(result.is_ok());
        assert!(events.len() >= 2);
        assert!(events.iter().all(|event| event.percent.is_none()));
    }

    #[test]
    fn defaults_to_auto_language_and_four_cpu_threads() {
        let options = TranscriptionOptions::default();
        assert_eq!(options.language, "auto");
        assert_eq!(options.threads, 4);
        assert!(options.validate().is_ok());
    }

    #[test]
    fn options_reject_invalid_languages_and_thread_counts() {
        assert!(
            TranscriptionOptions {
                language: "fr;touch".to_owned(),
                threads: 4,
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TranscriptionOptions {
                language: "f".to_owned(),
                threads: 4,
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TranscriptionOptions {
                language: "fr".to_owned(),
                threads: 0,
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TranscriptionOptions {
                language: "fr".to_owned(),
                threads: 65,
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn initial_prompt_combines_context_and_lexicon() -> Result<(), Box<dyn std::error::Error>> {
        let options = TranscriptionOptions {
            initial_prompt: Some("  Cours de sécurité   réseau ".to_owned()),
            lexicon_terms: vec!["QoS".to_owned(), "VoIP".to_owned(), "qos".to_owned()],
            ..TranscriptionOptions::default()
        }
        .validate()?;
        assert_eq!(options.lexicon_terms, vec!["QoS".to_owned(), "VoIP".to_owned()]);
        assert_eq!(
            options.effective_prompt().as_deref(),
            Some("Cours de sécurité réseau. Noms propres et termes techniques : QoS, VoIP"),
        );
        Ok(())
    }

    #[test]
    fn course_profile_resolution_uses_one_language_and_specificity_order()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = CourseTranscriptionProfile {
            language: Some("en".to_owned()),
            initial_prompt: Some("Cours de bases de données distribuées".to_owned()),
            lexicon_terms: vec!["sharding".to_owned(), "réplication".to_owned()],
        };
        let inherited =
            TranscriptionOptions { language: "fr".to_owned(), ..TranscriptionOptions::default() }
                .resolve_for_course(&profile)?;
        assert_eq!(inherited.language, "en");
        assert_eq!(inherited.language_override, None);
        assert_eq!(inherited.lexicon_terms, vec!["sharding", "réplication"]);
        assert_eq!(
            inherited.initial_prompt.as_deref(),
            Some("Cours de bases de données distribuées")
        );

        let explicit = TranscriptionOptions {
            language: "fr".to_owned(),
            language_override: Some("pt".to_owned()),
            initial_prompt: Some("Contexte de cette séance".to_owned()),
            lexicon_terms: vec!["PostgreSQL".to_owned()],
            ..TranscriptionOptions::default()
        }
        .resolve_for_course(&profile)?;
        assert_eq!(explicit.language, "pt");
        assert_eq!(
            explicit.effective_prompt().as_deref(),
            Some(
                "Cours de bases de données distribuées. Contexte de cette séance. Noms propres et termes techniques : sharding, réplication, PostgreSQL"
            )
        );
        Ok(())
    }

    #[test]
    fn course_profile_prompt_and_lexicon_can_be_replaced_explicitly()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = CourseTranscriptionProfile {
            language: Some("en".to_owned()),
            initial_prompt: Some("Contexte du cours".to_owned()),
            lexicon_terms: vec!["sharding".to_owned()],
        };
        let options = TranscriptionOptions {
            language: "fr".to_owned(),
            initial_prompt: Some("Contexte ponctuel".to_owned()),
            lexicon_terms: vec!["PostgreSQL".to_owned()],
            replace_initial_prompt: true,
            replace_lexicon: true,
            ..TranscriptionOptions::default()
        }
        .resolve_for_course(&profile)?;
        assert_eq!(options.language, "en");
        assert_eq!(options.initial_prompt.as_deref(), Some("Contexte ponctuel"));
        assert_eq!(options.lexicon_terms, vec!["PostgreSQL"]);
        Ok(())
    }

    #[test]
    fn old_serialized_options_deserialize_with_empty_context()
    -> Result<(), Box<dyn std::error::Error>> {
        let options: TranscriptionOptions =
            serde_json::from_str(r#"{"language":"fr","threads":2}"#)?;
        assert_eq!(options.initial_prompt, None);
        assert!(options.lexicon_terms.is_empty());
        Ok(())
    }

    #[test]
    fn prompt_and_lexicon_limits_are_enforced() {
        let long_prompt = "x".repeat(401);
        assert!(
            TranscriptionOptions {
                initial_prompt: Some(long_prompt),
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TranscriptionOptions {
                lexicon_terms: (0..33).map(|index| format!("terme-{index}")).collect(),
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            TranscriptionOptions {
                lexicon_terms: vec!["x".repeat(65)],
                ..TranscriptionOptions::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn output_rejects_control_characters_in_segment_text_and_speaker_label() {
        let text_with_control = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 1_000,
                text: "Bonjour\u{0007}".to_owned(),
                speaker_label: None,
                confidence: None,
            }],
        };
        assert!(text_with_control.validate().is_err());

        let label_with_control = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 1_000,
                text: "Bonjour".to_owned(),
                speaker_label: Some("Professeur\u{0007}".to_owned()),
                confidence: None,
            }],
        };
        assert!(label_with_control.validate().is_err());

        let label_with_newline = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 1_000,
                text: "Bonjour".to_owned(),
                speaker_label: Some("Professeur\nassistant".to_owned()),
                confidence: None,
            }],
        };
        assert!(label_with_newline.validate().is_err());
    }

    #[test]
    fn output_accepts_an_empty_transcription_after_manual_review() {
        let output = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: Vec::new(),
        };
        assert!(output.validate().is_ok());
    }

    #[test]
    fn output_rejects_invalid_or_out_of_order_segments() {
        let output = TranscriptionOutput {
            detected_language: Some("fr".to_owned()),
            diagnostics: Vec::new(),
            segments: vec![
                TranscriptionSegment {
                    start_ms: 1_000,
                    end_ms: 2_000,
                    text: "deuxième".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
                TranscriptionSegment {
                    start_ms: 500,
                    end_ms: 800,
                    text: "premier".to_owned(),
                    speaker_label: None,
                    confidence: None,
                },
            ],
        };
        assert!(output.validate().is_err());
    }
}
