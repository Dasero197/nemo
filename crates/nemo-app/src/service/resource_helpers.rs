// Internal helpers for the service layer.
use super::*;

#[cfg(test)]
pub(super) fn split_context_text(text: &str, max_chars: usize) -> Vec<String> {
    split_semantic_text_by_chars(text, max_chars)
}

pub(super) fn id_matches(full_id: &str, query: &str) -> bool {
    let normalized_id = full_id.to_ascii_lowercase().replace('-', "");
    let normalized_query = query.to_ascii_lowercase().replace('-', "");
    if normalized_query.is_empty()
        || !normalized_query.is_ascii()
        || normalized_query.len() > normalized_id.len()
    {
        return false;
    }

    // Les références affichées sont formées des 4 premiers et 12 derniers
    // caractères de l'UUID. On accepte aussi leurs préfixes partiels.
    if normalized_query.len() <= 4 {
        return normalized_id.starts_with(&normalized_query);
    }
    if normalized_query.len() <= 8 {
        // Compatibilité avec les anciennes références (8 premiers caractères).
        return normalized_id.starts_with(&normalized_query)
            || (normalized_id.starts_with(&normalized_query[..4])
                && normalized_id[20..].starts_with(&normalized_query[4..]));
    }
    if normalized_query.len() <= 16 {
        return normalized_id.starts_with(&normalized_query[..4])
            && normalized_id[20..].starts_with(&normalized_query[4..]);
    }

    // Compatibilité avec les UUID complets et leurs préfixes.
    normalized_id.starts_with(&normalized_query)
}
pub(super) fn ingest_outcome(registration: MaterialRegistration) -> IngestOutcome {
    IngestOutcome {
        material: registration.material,
        created: registration.created,
        session_linked: registration.session_linked,
        session_pages_updated: registration.session_pages_updated,
        session_pages: None,
    }
}

/// Refuse toute modification des sources d'un cours terminé ou archivé : import,
/// enregistrement, lien, retrait, portion de pages.
pub(super) fn ensure_course_accepts_sources(course: &Course) -> Result<(), AppError> {
    match course.status {
        CourseStatus::Active => Ok(()),
        CourseStatus::Ended => Err(CoreError::Conflict(format!(
            "le cours `{}` est terminé : sa liste de documents est figée ; rouvre-le avec `nemo course reopen {course_ref}` pour ajouter, lier ou retirer des sources",
            course.name,
            course_ref = course.id.short_ref()
        ))
        .into()),
        CourseStatus::Archived => Err(CoreError::Conflict(format!(
            "le cours `{}` est archivé : il est en lecture seule",
            course.name
        ))
        .into()),
    }
}

/// Refuse toute création ou tout archivage de séance hors d'un cours en cours.
pub(super) fn ensure_course_accepts_sessions(course: &Course) -> Result<(), AppError> {
    match course.status {
        CourseStatus::Active => Ok(()),
        CourseStatus::Ended => Err(CoreError::Conflict(format!(
            "le cours `{}` est terminé : ses séances sont figées ; rouvre-le avec `nemo course reopen {course_ref}` pour en créer, archiver ou désarchiver",
            course.name,
            course_ref = course.id.short_ref()
        ))
        .into()),
        CourseStatus::Archived => ensure_course_accepts_operations(course),
    }
}

/// Refuse tout traitement (digest, transcription…) sur un cours archivé ; les
/// quiz ne passent pas par cette garde.
pub(super) fn ensure_course_accepts_operations(course: &Course) -> Result<(), AppError> {
    if course.status.accepts_operations() {
        return Ok(());
    }
    Err(CoreError::Conflict(format!(
        "le cours `{}` est archivé : il est en lecture seule, aucun traitement n'est possible",
        course.name
    ))
    .into())
}

/// Refuse une portion qui dépasse la dernière page du document.
pub(super) fn ensure_pages_within(
    material_name: &str,
    pages: &PageSelection,
    page_count: u32,
) -> Result<(), AppError> {
    if let Some(ranges) = pages.ranges()
        && ranges.last_page() > page_count
    {
        return Err(CoreError::Conflict(format!(
            "`{material_name}` compte {page_count} page(s) : les pages {ranges} dépassent la fin du document"
        ))
        .into());
    }
    Ok(())
}

/// Refuse une portion de pages sur un média non paginé.
pub(super) fn ensure_paginated(
    material_name: &str,
    media_kind: MediaKind,
    pages: &PageSelection,
) -> Result<(), AppError> {
    if matches!(pages, PageSelection::Ranges(_)) && media_kind != MediaKind::Pdf {
        return Err(CoreError::Conflict(format!(
            "`{material_name}` n'est pas un document paginé ({}) : --pages ne s'applique qu'aux PDF",
            media_kind.as_str()
        ))
        .into());
    }
    Ok(())
}

pub(super) fn material_storage_path(
    year_directory: &str,
    course_slug: &str,
    course_reference: &str,
    material_id: &str,
    extension: &str,
) -> std::path::PathBuf {
    let year = year_directory;
    let course = safe_path_segment(course_slug);
    let extension = if extension.bytes().all(|value| value.is_ascii_alphanumeric()) {
        extension
    } else {
        "bin"
    };
    std::path::PathBuf::from("academic-years")
        .join(year)
        .join("courses")
        .join(format!("{}_{}", course_reference, course))
        .join("materials")
        .join(material_id)
        .join(format!("original.{extension}"))
}

pub(super) fn safe_path_segment(value: &str) -> String {
    let mut output = String::new();
    let mut separator = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_ascii_alphanumeric() {
            if separator && !output.is_empty() {
                output.push('-');
            }
            separator = false;
            output.push(character);
        } else if character.is_ascii() {
            separator = true;
        } else {
            // Labels académiques sont des données, pas des chemins ; les
            // caractères Unicode sont séparés plutôt que recopiés dans le chemin.
            separator = true;
        }
    }
    if output.is_empty() { "item".to_owned() } else { output }
}

/// Nom du dossier d'une année sous `academic-years/`. Un libellé dont le nom est
/// réservé par Windows (`aux`, `com1`…) reçoit la référence courte de l'année, pour
/// que le dossier reste exportable et distinct de tout autre ; un dossier déjà créé
/// sous l'ancien nom réservé est réutilisé, pour ne jamais couper une année en deux.
pub(super) fn year_directory_name(
    label: &str,
    year_reference: &str,
    legacy_exists: impl FnOnce(&str) -> bool,
) -> String {
    let plain = safe_path_segment(label);
    if !is_windows_reserved(&plain) || legacy_exists(&plain) {
        plain
    } else {
        format!("{plain}-{year_reference}")
    }
}

impl NemoApp {
    /// Dossier d'une année dans ce vault (voir [`year_directory_name`]).
    pub(super) fn year_directory(&self, label: &str, year_reference: &str) -> String {
        year_directory_name(label, year_reference, |plain| {
            self.vault
                .resolve_relative(format!("academic-years/{plain}"))
                .is_ok_and(|path| path.is_dir())
        })
    }
}

/// Noms que Windows réserve à ses périphériques, quelle que soit l'extension.
const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Vrai si le segment est un nom réservé par Windows (`aux`, `con.txt`, `COM1`…).
pub(super) fn is_windows_reserved(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    WINDOWS_RESERVED.contains(&lower.split('.').next().unwrap_or_default())
}

/// Nom portable d'un ancien dossier d'année réservé par Windows (`aux` devient
/// `aux-dossier`) : chemin virtuel d'un package, jamais un dossier du vault.
pub(super) fn unreserved_segment(segment: &str) -> String {
    if is_windows_reserved(segment) { format!("{segment}-dossier") } else { segment.to_owned() }
}

pub(super) fn slugify(value: &str) -> String {
    let mut slug = String::new();
    let mut separator_pending = false;

    for character in value.trim().chars().flat_map(char::to_lowercase) {
        let replacement = match character {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
            'æ' => Some("ae"),
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => Some("c"),
            'ď' | 'đ' | 'ð' => Some("d"),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
            'ĝ' | 'ğ' | 'ġ' | 'ģ' => Some("g"),
            'ĥ' | 'ħ' => Some("h"),
            'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
            'ĵ' => Some("j"),
            'ķ' => Some("k"),
            'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => Some("l"),
            'ñ' | 'ń' | 'ņ' | 'ň' | 'ŋ' => Some("n"),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
            'œ' => Some("oe"),
            'ŕ' | 'ŗ' | 'ř' => Some("r"),
            'ś' | 'ş' | 'š' | 'ŝ' | 'ș' => Some("s"),
            'ß' => Some("ss"),
            'ţ' | 'ť' | 'ŧ' | 'þ' => Some("t"),
            'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
            'ŵ' => Some("w"),
            'ý' | 'ÿ' | 'ŷ' => Some("y"),
            'ź' | 'ż' | 'ž' => Some("z"),
            'a'..='z' | '0'..='9' => {
                if separator_pending && !slug.is_empty() {
                    slug.push('-');
                }
                separator_pending = false;
                slug.push(character);
                continue;
            }
            // Les marques combinantes suivent la lettre accentuée et ne
            // doivent ni disparaître en séparateur ni couper le slug.
            '\u{0300}'..='\u{036f}' => continue,
            _ => None,
        };

        if let Some(replacement) = replacement {
            if separator_pending && !slug.is_empty() {
                slug.push('-');
            }
            separator_pending = false;
            slug.push_str(replacement);
        } else if !slug.is_empty() {
            separator_pending = true;
        }
    }

    if slug.is_empty() { "cours".to_owned() } else { slug }
}

/// Borne un message d'échec avant de l'enregistrer dans un job ou un manifeste.
/// Le milieu est omis, le début et la fin restent : un outil externe écrit sa
/// vraie erreur en dernier.
pub(super) fn truncate_failure_message(message: &str) -> String {
    const HEAD_CHARS: usize = 600;
    const TAIL_CHARS: usize = 1_200;
    let total = message.chars().count();
    if total <= HEAD_CHARS + TAIL_CHARS {
        return message.to_owned();
    }
    let head = message.chars().take(HEAD_CHARS).collect::<String>();
    let tail = message.chars().skip(total - TAIL_CHARS).collect::<String>();
    let omitted = total - HEAD_CHARS - TAIL_CHARS;
    format!("{head}\n… [{omitted} caractères omis] …\n{tail}")
}

#[cfg(test)]
mod failure_message_tests {
    use super::truncate_failure_message;

    #[test]
    fn a_short_failure_is_kept_whole() {
        assert_eq!(truncate_failure_message("ffmpeg a échoué"), "ffmpeg a échoué");
    }

    #[test]
    fn a_long_failure_keeps_its_first_and_last_lines() {
        let message =
            format!("ffmpeg a terminé avec le code 1 : {}\nFINAL_ERROR", "é".repeat(20_000));
        let stored = truncate_failure_message(&message);
        assert!(stored.starts_with("ffmpeg a terminé avec le code 1"), "{stored}");
        assert!(stored.ends_with("FINAL_ERROR"), "{stored}");
        assert!(stored.contains("caractères omis"), "{stored}");
        assert!(stored.chars().count() < 1_900, "{}", stored.chars().count());
    }
}
