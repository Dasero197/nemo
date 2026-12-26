//! Résultats, contextes et artefacts stockés des digests et de leur revue.

use super::*;

/// Extrait de contexte avec provenance et intervalle source explicites.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestContextChunk {
    pub chunk_id: String,
    pub source_id: String,
    pub source_kind: String,
    pub source_title: String,
    pub source_media_kind: String,
    /// `pdf_page`, `text_file` ou `approved_transcript`.
    pub source_format: String,
    pub source_revision_id: Option<String>,
    pub page_number: Option<u32>,
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub content: String,
    /// Compaction appliquée au contenu (mode, version, empreinte de la
    /// source) ; absente des paquets préparés avant la compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<ChunkCompaction>,
}

/// Paquet déterministe préparé pour une génération IA ultérieure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestPreparedPacket {
    pub schema_version: u32,
    pub packet_id: String,
    pub session_id: String,
    pub session_title: String,
    pub created_at: String,
    pub chunks: Vec<DigestContextChunk>,
    pub lexicon_terms: Vec<String>,
    pub omitted_materials: Vec<DigestOmittedMaterial>,
    pub status: String,
    /// Empreinte sémantique des entrées du paquet (sources, paramètres
    /// d'extraction, extraits, lexique, exclusions). Deux préparations aux
    /// entrées identiques partagent le même paquet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_fingerprint: Option<String>,
}

impl DigestPreparedPacket {
    /// Cause et remède d'un paquet sans aucun extrait : une seule phrase pour tous les flux
    /// qui en ont besoin (digest, plan, estimation, topics, préparation). Sans ressource liée,
    /// elle nomme les commandes qui en ajoutent ; sinon elle liste les ressources ignorées
    /// avec leur motif, qui dit déjà comment les rendre exploitables.
    #[must_use]
    pub fn empty_packet_advice(&self) -> String {
        if self.omitted_materials.is_empty() {
            return "la séance n'a aucune ressource exploitable : lie un document avec `nemo doc link` ou transcris un enregistrement avec `nemo transcribe`, puis relance `nemo digest prepare`".to_owned();
        }
        let ignored = self
            .omitted_materials
            .iter()
            .map(|material| format!("{} ({})", material.title, material.reason))
            .collect::<Vec<_>>()
            .join(" ; ");
        format!(
            "toutes les ressources de la séance sont ignorées : {ignored} ; `nemo doc list` les liste, `nemo doc link` en lie une autre, puis relance `nemo digest prepare`"
        )
    }
}

/// Résultat de `digest prepare` : le paquet actif et le fait qu'il ait été
/// réutilisé parce que rien n'a changé depuis sa préparation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestPreparation {
    pub packet: DigestPreparedPacket,
    pub reused_existing: bool,
    /// Compactions IA enregistrées mais écartées (contrôles de fidélité non respectés) : les
    /// extraits concernés ont gardé leur normalisation.
    pub unusable_compactions: Vec<super::compaction::UnusableCompaction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DigestOmittedMaterial {
    pub source_id: String,
    pub title: String,
    pub media_kind: String,
    pub reason: String,
    pub explicitly_excluded: bool,
}

#[derive(Debug, Clone)]
pub(super) struct PreparedDigestPacketCandidate {
    pub(super) created_at: DateTime<chrono::FixedOffset>,
    pub(super) packet_id: String,
    pub(super) relative_path: String,
    pub(super) sha256: String,
}

/// Résultat d'une génération immuable, toujours proposé à la revue humaine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunOutcome {
    pub job_id: String,
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub packet_id: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    /// Profils ayant effectivement produit une réponse pendant ce run.
    pub provider_profiles_used: Vec<String>,
    pub item_count: usize,
    pub source_questions_created_count: usize,
    pub source_questions_revised_count: usize,
    /// Motif de chaque question des sources écartée car invalide.
    pub source_questions_dropped: Vec<String>,
    /// Motif de chaque élément ou preuve du digest écarté parce que la source ne le confirme pas.
    #[serde(default)]
    pub digest_items_dropped: Vec<String>,
    pub enriched_item_count: usize,
    pub review_state: String,
    pub digest_path: String,
    pub raw_response_path: String,
    pub request_path: String,
    pub manifest_path: String,
    /// Origine du résultat : génération, reprise ou réutilisation d'un run terminé.
    pub disposition: DigestRunDisposition,
    /// Runs incomplets abandonnés avant cette génération (`--abandon`).
    pub abandoned_run_references: Vec<String>,
}

/// Origine du résultat d'un `digest run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestRunDisposition {
    /// Nouveau run métier exécuté par le moteur nemo-ai.
    Generated,
    /// Run incomplet repris : seules ses étapes non validées ont été rejouées.
    Resumed,
    /// Run incomplet repris, mais dont aucune étape validée n'a pu être
    /// réutilisée (limites du profil changées depuis le premier lancement :
    /// le découpage, donc les identifiants d'unités, a changé) : tout a été
    /// rejoué.
    ResumedReplayed,
    /// Run terminé aux mêmes entrées renvoyé tel quel, sans nouveau run ni appel IA.
    ReusedExisting,
}

/// Choix explicite de `digest run` face aux runs existants de la séance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum DigestRunMode {
    /// Règles par défaut : reprise d'un run incomplet aux mêmes entrées,
    /// réutilisation d'un run terminé aux mêmes entrées, refus si un run
    /// incomplet porte sur d'autres entrées.
    #[default]
    Auto,
    /// Réutilise le run terminé aux mêmes entrées ; refusé s'il n'y en a pas.
    Reuse,
    /// Recalcul complet ; refusé tant qu'un run incomplet attend une décision.
    Recompute,
    /// Abandonne les runs incomplets de la séance puis recalcule.
    Abandon,
    /// Reprend explicitement ce run incomplet, avec ses entrées d'origine.
    Resume { run_reference: String },
}

/// Run Digest existant d'une séance, vu par le préflight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestExistingRun {
    pub session_id: String,
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub provider_profile_id: String,
    pub model: String,
    pub packet_id: String,
    /// Mêmes sources, niveau, consigne, profil, modèle et version sémantique.
    pub same_inputs: bool,
    /// Run créé par l'ancien pipeline : ni reprenable ni bloquant.
    pub legacy_pipeline: bool,
    pub validated_steps: usize,
    pub can_resume: bool,
    /// Le run peut être abandonné : il est libre, même quand le reprendre est inutile.
    pub abandonable: bool,
    /// Le verrou du run est tenu par une autre commande : attendre sa fin suffit.
    pub locked: bool,
    pub unavailable_reason: Option<String>,
}

/// État des runs Digest d'une séance avant génération ; aucun appel IA.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunPreflight {
    pub session_id: String,
    pub digest_input_fingerprint: String,
    /// Dernier run terminé aux mêmes entrées, encore en attente de revue ou relu.
    pub completed: Option<DigestExistingRun>,
    /// Runs non aboutis de la séance, du plus récent au plus ancien.
    pub incomplete: Vec<DigestExistingRun>,
}

/// Plan Digest calculé par le moteur nemo-ai, sans appel fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestPlanningReport {
    pub session_id: String,
    pub packet_id: String,
    pub packet_sha256: String,
    pub detail_level: String,
    /// Empreinte métier comparée par le préflight de `digest run`.
    pub digest_input_fingerprint: String,
    /// Mode, budgets, unités Map et estimation Reduce, tels que l'exécution les appliquerait.
    pub plan: nemo_ai::AiExecutionPlan,
    /// Plan de l'extraction des questions des sources, jouée à chaque `digest run` ;
    /// absent si son calcul a échoué (le diagnostic `plan` ne doit pas échouer pour autant).
    pub source_questions_plan: Option<nemo_ai::AiExecutionPlan>,
    /// Appels et jetons annoncés par les deux plans.
    pub workload: crate::AiWorkload,
    /// Verdict de cette charge face aux seuils de l'entrée.
    pub assessment: crate::WorkloadAssessment,
}

/// Ce que `digest run` ferait des runs existants, avant tout appel fournisseur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum DigestRunPlanDecision {
    /// Nouveau run : tout le plan sera joué.
    Generate,
    /// Run terminé aux mêmes entrées renvoyé tel quel : aucun appel.
    Reuse,
    /// Reprise d'un run incomplet : seules les étapes non validées sont rejouées.
    Resume {
        run_reference: String,
        validated_steps: u64,
        /// Charge consignée par le run quand il a été accepté.
        stored: Option<crate::WorkloadRecord>,
    },
}

/// Charge d'un `digest run` ou d'une reprise, mesurée sans appel ni écriture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunAssessment {
    pub decision: DigestRunPlanDecision,
    /// Plan complet ; absent si la réutilisation n'appelle rien ou si le plan a échoué
    /// (le vrai run rapportera lui-même cette erreur).
    pub workload: Option<crate::AiWorkload>,
    /// Verdict sur la charge restante (la charge entière hors reprise).
    pub assessment: Option<crate::WorkloadAssessment>,
}

impl DigestRunAssessment {
    /// Charge entière ou restante que ce run enverrait vraiment.
    #[must_use]
    pub fn effective_workload(&self) -> Option<crate::AiWorkload> {
        let workload = self.workload.as_ref()?;
        Some(match &self.decision {
            DigestRunPlanDecision::Resume { validated_steps, .. } => {
                workload.remaining(*validated_steps)
            }
            _ => workload.clone(),
        })
    }

    /// Une reprise dont l'accord est déjà consigné et dont le plan n'a pas grandi
    /// ne redemande rien.
    #[must_use]
    pub fn already_confirmed(&self) -> bool {
        match (&self.decision, &self.workload) {
            (DigestRunPlanDecision::Resume { stored: Some(stored), .. }, Some(workload)) => {
                stored.confirmed && !stored.is_exceeded_by(workload)
            }
            _ => false,
        }
    }

    /// Appels consignés à l'acceptation, quand le plan a grandi depuis.
    #[must_use]
    pub fn grown_from_calls(&self) -> Option<u64> {
        match (&self.decision, &self.workload) {
            (DigestRunPlanDecision::Resume { stored: Some(stored), .. }, Some(workload))
                if stored.confirmed && stored.is_exceeded_by(workload) =>
            {
                Some(stored.total_calls)
            }
            _ => None,
        }
    }
}

/// Résumé d'un run Digest non abouti et de son opération nemo-ai.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestResumableRunSummary {
    pub job_reference: String,
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub job_state: String,
    pub run_state: String,
    /// Opération nemo-ai du run, si elle a été enregistrée dans son manifeste.
    pub ai_operation_id: Option<String>,
    /// État de l'opération nemo-ai (`running`, `failed`, `interrupted`, `absent`).
    pub ai_operation_state: String,
    /// Nombre d'exécutions de l'opération (première exécution et reprises).
    pub ai_executions: u32,
    /// Étapes déjà validées, qu'une reprise ne rejouera pas.
    pub validated_steps: usize,
    pub provider_profile_id: String,
    pub model: String,
    pub packet_id: String,
    pub attempt_count: u32,
    /// Run créé par l'ancien pipeline Digest, sans opération nemo-ai.
    pub legacy_pipeline: bool,
    /// Empreinte métier des entrées du run (absente pour l'ancien pipeline).
    pub digest_input_fingerprint: Option<String>,
    pub can_resume: bool,
    /// Le run peut être abandonné : il est libre, même quand le reprendre est inutile.
    pub abandonable: bool,
    /// Le verrou du run est tenu par une autre commande : attendre sa fin suffit.
    pub locked: bool,
    pub unavailable_reason: Option<String>,
    /// Charge acceptée, consignée dans les options du job (absente si aucune
    /// n'a été demandée) : un run non abouti n'a pas de manifeste qui la porte.
    pub workload: Option<serde_json::Value>,
    /// Diagnostic de l'échec de la dernière tentative, exposé sans corps brut fournisseur.
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    /// La dernière tentative a échoué faute d'aucun élément dans le résultat : reprendre
    /// rejouerait le même résultat, seul un nouveau run (`--abandon`) peut changer l'issue.
    pub empty_result: bool,
}

/// Run Digest remplacé par une reprise plus récente du même job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunReplacement {
    /// Référence courte du run désigné, qui n'est plus la dernière tentative.
    pub replaced_reference: String,
    /// Référence courte de la tentative la plus récente du même job.
    pub newest_reference: String,
    /// La tentative la plus récente a abouti : il n'y a plus rien à reprendre.
    pub newest_succeeded: bool,
}

pub(super) struct DigestResumeContext {
    pub(super) job_reference: String,
    pub(super) expected_options: serde_json::Value,
    pub(super) source_run_directory: PathBuf,
    pub(super) source_job_was_running: bool,
    /// Opération nemo-ai du run source, si elle a été observée.
    pub(super) ai_operation_id: Option<String>,
    // La possession du verrou empêche deux reprises concurrentes du même run.
    pub(super) _source_lock: File,
}

/// Décision humaine appliquée à un élément de digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestReviewDecision {
    Approve,
    Reject,
}

/// Élément du digest fusionné avec son dernier état de revue humain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewItem {
    pub item: DigestItem,
    /// `needs_review`, `unsupported`, `approved` ou `rejected`.
    pub review_state: String,
    pub review_reason: Option<String>,
}

/// Vue de revue d'un run de digest, sans modifier l'artefact IA original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewDraft {
    pub run_id: String,
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub digest_path: String,
    pub review_revision: u64,
    pub review_snapshot_path: Option<String>,
    pub approved_count: usize,
    pub rejected_count: usize,
    pub pending_count: usize,
    pub items: Vec<DigestReviewItem>,
}

/// Résultat d'une décision ou correction d'élément.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestReviewOutcome {
    pub run_reference: String,
    pub session_id: String,
    pub item_id: String,
    pub review_state: String,
    pub review_revision: u64,
    pub snapshot_path: String,
}

/// Résultat de l'adoption versionnée des éléments approuvés en notes Markdown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestNotesAdoptionOutcome {
    pub run_reference: String,
    pub session_id: String,
    pub review_revision: u64,
    pub approved_items: usize,
    pub path: String,
    pub sha256: String,
}

/// Résumé immuable d'un run digest présenté dans une comparaison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunSummary {
    pub run_id: String,
    pub run_reference: String,
    pub created_at: String,
    pub provider_profile_id: String,
    pub provider_kind: String,
    pub model: String,
    pub item_count: usize,
}

/// Différences de contenu observées pour un élément portant le même ID dans les deux runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestItemChange {
    pub item_id: String,
    pub changed_fields: Vec<String>,
    pub before: DigestItem,
    pub after: DigestItem,
}

/// Mesure déterministe de l'utilisation des sources disponibles par un digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestSourceCoverageSnapshot {
    pub available_source_ids: Vec<String>,
    pub cited_source_ids: Vec<String>,
    pub uncited_source_ids: Vec<String>,
    pub evidence_reference_count: usize,
    pub coverage_percent: Option<u8>,
}

/// Variation du nombre de preuves attachées à une ressource entre deux runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestEvidenceCountDelta {
    pub resource_id: String,
    pub before_count: usize,
    pub after_count: usize,
    pub delta: i64,
}

/// Comparaison de couverture des sources disponibles et effectivement citées.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestSourceCoverageDiff {
    pub before: DigestSourceCoverageSnapshot,
    pub after: DigestSourceCoverageSnapshot,
    pub added_source_ids: Vec<String>,
    pub removed_source_ids: Vec<String>,
    pub newly_cited_source_ids: Vec<String>,
    pub no_longer_cited_source_ids: Vec<String>,
    pub evidence_count_deltas: Vec<DigestEvidenceCountDelta>,
}

/// Diff déterministe entre un run digest et le run réussi précédent de la même séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestRunDiffOutcome {
    pub session_id: String,
    pub session_title: String,
    pub previous_run: DigestRunSummary,
    pub current_run: DigestRunSummary,
    pub added_items: Vec<DigestItem>,
    pub removed_items: Vec<DigestItem>,
    pub changed_items: Vec<DigestItemChange>,
    pub unchanged_items: usize,
    pub source_coverage: DigestSourceCoverageDiff,
}

/// Catalogue PDF courant calculé depuis le dernier run réussi d'une séance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DigestExportCatalog {
    pub run_reference: String,
    pub session_id: String,
    pub session_title: String,
    pub review_revision: u64,
    pub catalog: ElementCatalog,
}

#[derive(Debug, Clone)]
pub(super) struct DigestRunLocation {
    pub(super) run_id: RunId,
    pub(super) session_id: String,
    pub(super) run_directory: PathBuf,
    pub(super) digest_path: String,
    pub(super) digest_sha256: String,
    pub(super) digest: nemo_domain::digest::DigestDraft,
    pub(super) created_at: DateTime<chrono::FixedOffset>,
    pub(super) provider_profile_id: String,
    pub(super) provider_kind: String,
    pub(super) model: String,
    pub(super) source_ids: Vec<String>,
    pub(super) session: Session,
    pub(super) course: Course,
    pub(super) year: AcademicYear,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredDigestReviewItem {
    pub(super) item_id: String,
    pub(super) review_state: String,
    pub(super) content_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) latex_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) explanation_override: Option<String>,
    pub(super) reason: Option<String>,
    pub(super) last_action: String,
    pub(super) updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredDigestReviewSnapshot {
    pub(super) schema_version: u32,
    pub(super) artifact_kind: String,
    pub(super) run_id: String,
    pub(super) digest_sha256: String,
    pub(super) revision: u64,
    pub(super) previous_sha256: Option<String>,
    pub(super) created_at: String,
    pub(super) items: Vec<StoredDigestReviewItem>,
}

/// Enregistrement incrémental de la revue : seuls les éléments modifiés par l'action,
/// à appliquer sur la révision précédente. Un instantané complet revient toutes les
/// `DIGEST_REVIEW_FULL_SNAPSHOT_EVERY` actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredDigestReviewDelta {
    pub(super) schema_version: u32,
    pub(super) artifact_kind: String,
    pub(super) run_id: String,
    pub(super) digest_sha256: String,
    pub(super) revision: u64,
    pub(super) previous_sha256: Option<String>,
    pub(super) created_at: String,
    pub(super) changes: Vec<StoredDigestReviewItem>,
}

/// Une action sur 50 écrit un instantané complet ; les autres écrivent un delta.
pub(super) const DIGEST_REVIEW_FULL_SNAPSHOT_EVERY: u64 = 50;

#[derive(Debug, Clone)]
pub(super) struct LoadedDigestReviewSnapshot {
    pub(super) snapshot: StoredDigestReviewSnapshot,
    pub(super) relative_path: String,
    pub(super) sha256: String,
}

pub(super) const MAX_PREPARED_PACKET_BYTES: u64 = 64 * 1024 * 1024;

pub(super) const MAX_PREPARED_PACKET_FILES: usize = 500;

pub(super) const MAX_PREPARED_PACKET_SCAN_BYTES: u64 = 512 * 1024 * 1024;

pub(super) const MAX_DIGEST_REVIEW_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024;

pub(super) const MAX_DIGEST_REVIEW_CONTENT_CHARS: usize = 20_000;

pub(super) const MAX_DIGEST_REVIEW_REASON_CHARS: usize = 2_000;

pub(super) const DEFAULT_DIGEST_REVIEW_REJECTION_REASON: &str = "rejeté lors de la revue humaine";

pub(super) const MAX_ADOPTED_NOTES_BYTES: usize = 2 * 1024 * 1024 + 16 * 1024;

pub(super) const MAX_DIGEST_RUN_DIRECTORIES: usize = 20_000;

#[derive(Debug, Clone)]
pub(super) struct ApprovedTranscriptContext {
    pub(super) revision: StoredTranscriptionRevision,
    pub(super) lexicon_terms: Vec<String>,
    pub(super) audio_duration_ms: Option<u64>,
}

#[cfg(test)]
pub(super) struct TranscriptContextChunk {
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
    pub(super) content: String,
}

pub(super) const MAX_DIGEST_TEXT_SOURCE_BYTES: u64 = 8 * 1024 * 1024;

pub(super) const MAX_DIGEST_TRANSCRIPT_BYTES: u64 = 32 * 1024 * 1024;

pub(super) const MAX_DIGEST_LEXICON_TERMS: usize = 128;

pub(super) const MAX_DIGEST_RESUME_JOB_SCAN: usize = 100;
