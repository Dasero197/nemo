use clap::{Args, Subcommand};
use nemo_domain::PageSelection;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub(crate) struct IngestAddArgs {
    /// Fichier source local à importer ; l'original n'est jamais modifié.
    #[arg(required_unless_present = "upload", conflicts_with = "upload")]
    pub(crate) path: Option<PathBuf>,
    /// Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local.
    #[arg(long, conflicts_with = "path")]
    pub(crate) upload: bool,
    /// Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire.
    #[arg(long, requires = "upload", conflicts_with = "path")]
    pub(crate) upload_tunnel: bool,
    /// Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other.
    #[arg(long)]
    pub(crate) source: String,
    /// Marque la ressource et ses copies de même empreinte comme confidentielles dès l'import.
    #[arg(long)]
    pub(crate) sensitive: bool,
    /// Cours propriétaire ; facultatif si --session est fourni.
    #[arg(long)]
    pub(crate) course: Option<String>,
    /// Séance cible ; permet de déduire le cours propriétaire.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
    /// Le début du fichier contient 5, 10, 15 ou 20 secondes de bruit ambiant sans parole.
    #[arg(long, value_name = "SECONDS", value_parser = parse_noise_sample_seconds)]
    pub(crate) noise_sample_seconds: Option<u64>,
    /// Pages d'un PDF retenues pour la séance, répétable : `--pages 3 --pages 7-9`
    /// ou `--pages 1-5,12`. Sans --pages, la séance utilise tout le document.
    /// Le fichier est toujours importé en entier ; exige une séance.
    #[arg(long = "pages", value_name = "PAGES", value_parser = parse_page_selection)]
    pub(crate) pages: Vec<PageSelection>,
}

/// Valide une valeur de --pages : `3`, `7-9`, `1-5,12` ou `all`.
pub(crate) fn parse_page_selection(value: &str) -> std::result::Result<PageSelection, String> {
    value.parse::<PageSelection>().map_err(|error| error.to_string())
}

/// Combine les occurrences de --pages (voir `PageSelection::combine`).
pub(crate) fn combine_page_selections(
    values: &[PageSelection],
) -> anyhow::Result<Option<PageSelection>> {
    Ok(PageSelection::combine(values)?)
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecordArgs {
    /// Séance cible ; défaut : séance active ou séance unique du contexte.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
    /// Provenance intellectuelle ; demandée interactivement si elle est absente.
    #[arg(long)]
    pub(crate) source: Option<String>,
    /// Marque confidentiel le document capturé, y compris s'il est récupéré plus tard.
    #[arg(long)]
    pub(crate) sensitive: bool,
    /// Identifiant exact d'un périphérique listé par `nemo audio devices`.
    #[arg(long)]
    pub(crate) device: Option<String>,
    /// Arrête automatiquement la capture après cette durée (1 à 86 400 secondes).
    /// Obligatoire avec --json, --no-interactive ou sans terminal.
    #[arg(
        long = "duration",
        alias = "duration-seconds",
        value_name = "SECONDS",
        value_parser = parse_capture_duration_seconds
    )]
    pub(crate) duration_seconds: Option<u64>,
    /// Enregistre ce préambule de bruit avant le début du cours (5, 10, 15 ou 20 secondes).
    /// L'audio est conservé en entier et le préambule sert uniquement à l'apprentissage du bruit.
    #[arg(long, value_name = "SECONDS", value_parser = parse_noise_sample_seconds)]
    pub(crate) noise_sample_seconds: Option<u64>,
}

fn parse_noise_sample_seconds(value: &str) -> std::result::Result<u64, String> {
    let seconds = value.parse::<u64>().map_err(|_| {
        "la durée de l'échantillon doit être un nombre entier de secondes".to_owned()
    })?;
    if !matches!(seconds, 5 | 10 | 15 | 20) {
        return Err("la durée de l'échantillon doit être 5, 10, 15 ou 20 secondes".to_owned());
    }
    Ok(seconds)
}

fn parse_capture_duration_seconds(value: &str) -> std::result::Result<u64, String> {
    let seconds = value
        .parse::<u64>()
        .map_err(|_| "la durée doit être un nombre entier de secondes".to_owned())?;
    if !(1..=86_400).contains(&seconds) {
        return Err("la durée doit être comprise entre 1 et 86 400 secondes".to_owned());
    }
    Ok(seconds)
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecordCommandArgs {
    #[command(subcommand)]
    pub(crate) command: Option<IngestRecordCommand>,
    #[command(flatten)]
    pub(crate) args: IngestRecordArgs,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IngestRecordCommand {
    /// Liste les périphériques d'entrée audio locaux.
    Devices,
}

#[derive(Debug, Args)]
pub(crate) struct IngestRecoverArgs {
    /// Filtre les captures sur une séance.
    #[arg(long, value_name = "SESSION")]
    pub(crate) session: Option<String>,
    /// Importe explicitement une capture par son identifiant exact.
    #[arg(long, value_name = "CAPTURE_ID")]
    pub(crate) import: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum IngestCommand {
    /// Importe un fichier et calcule signature, SHA-256 et taille.
    Add(IngestAddArgs),
    /// Enregistre le microphone dans une séance avec des contrôles adaptés au terminal.
    Record(IngestRecordCommandArgs),
    /// Liste les captures récupérables ; l'import nécessite une sélection explicite.
    Recover(IngestRecoverArgs),
    /// Supprime une ou plusieurs captures récupérables encore présentes en staging.
    Discard {
        /// Identifiants UUID exacts des captures (voir `nemo ingest recover`)
        #[arg(value_name = "CAPTURE_ID", required = true, num_args = 1..)]
        capture_ids: Vec<String>,
    },
}

#[derive(Debug, Args)]
pub(crate) struct DocListArgs {
    /// Affiche toutes les ressources actives du vault, même celles qui ne sont liées à aucune séance.
    #[arg(long, conflicts_with_all = ["course", "session", "archived"])]
    pub(crate) all: bool,
    /// Affiche uniquement les ressources archivées ; peut être combiné avec --course ou --session.
    #[arg(long, conflicts_with = "all")]
    pub(crate) archived: bool,
    /// Limite à un cours ; sans valeur, utilise le cours courant.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub(crate) course: Option<String>,
    /// Limite à une séance ; sans valeur, utilise la séance courante.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    pub(crate) session: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DocListEntry {
    pub(crate) id: String,
    pub(crate) original_name: String,
    pub(crate) course_id: String,
    pub(crate) course_name: String,
    pub(crate) source_kind: String,
    pub(crate) media_kind: String,
    pub(crate) stored_path: String,
    pub(crate) sha256: String,
    pub(crate) size_bytes: u64,
    pub(crate) metadata: serde_json::Value,
    pub(crate) sensitive: bool,
    pub(crate) original_removed: bool,
    pub(crate) created_at: String,
    pub(crate) sessions: Vec<DocListSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) archived_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) open_command: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct DocListSession {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) session_date: String,
    pub(crate) status: String,
    /// Pages retenues pour cette séance ; absent : document entier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pages: Option<String>,
}

#[derive(Debug, Subcommand)]
pub(crate) enum DocCommand {
    /// Ajoute un support (alias de ingest add).
    Add(IngestAddArgs),
    /// Liste les ressources.
    List(DocListArgs),
    /// Affiche les métadonnées d'une ressource.
    Show {
        /// Ressource : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
        reference: String,
    },
    /// Ouvre le fichier original d'une ressource dans l'application système.
    Open {
        /// Ressource : nom de fichier original, identifiant complet ou court (préfixe material: accepté)
        reference: String,
    },
    /// Marque une ressource et ses copies de même empreinte comme confidentielles.
    Mark {
        /// Ressource : nom de fichier original, identifiant complet ou court.
        reference: String,
        /// Confirme que la marque posée est « confidentiel ».
        #[arg(long, required = true)]
        sensitive: bool,
    },
    /// Retire l'étiquette confidentielle d'une ressource et de ses copies de même empreinte.
    Unmark {
        /// Ressource : nom de fichier original, identifiant complet ou court.
        reference: String,
    },
    /// Supprime l'original d'une ressource confidentielle en gardant ses données dérivées.
    Withhold {
        /// Ressource confidentielle : nom de fichier original, identifiant complet ou court.
        reference: String,
    },
    /// Lie une ou plusieurs ressources à une ou plusieurs séances de leur cours.
    Link {
        /// Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        resources: Vec<String>,
        /// Séance cible, répétable ; défaut : séance active.
        #[arg(long = "session", value_name = "SESSION")]
        sessions: Vec<String>,
        /// Pages d'un PDF retenues pour ces séances, répétable : `--pages 3 --pages 7-9`
        /// ou `--pages 1-5,12` ; `--pages all` rend tout le document. Sans --pages, un
        /// nouveau lien couvre tout le document et un lien existant garde sa portion.
        #[arg(long = "pages", value_name = "PAGES", value_parser = parse_page_selection)]
        pages: Vec<PageSelection>,
    },
    /// Retire l'association d'une ou plusieurs ressources à une séance, sans supprimer de fichier.
    Unlink {
        /// Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        resources: Vec<String>,
        /// Séance cible ; défaut : séance active.
        #[arg(long)]
        session: Option<String>,
    },
    /// Accepte un original modifié à la main : enregistre son contenu actuel ; extractions et digests faits sur l'ancien contenu ne sont plus réutilisés.
    Refresh {
        /// Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        references: Vec<String>,
    },
    /// Retire une ou plusieurs ressources du catalogue et supprime leur fichier source ; preuves et runs sont conservés.
    Remove {
        /// Ressources : nom de fichier original, identifiant complet ou court (préfixe material: accepté).
        #[arg(value_name = "RESOURCE", required = true, num_args = 1..)]
        references: Vec<String>,
    },
}
