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

    // Un préfixe de l'UUID est toujours accepté. Les références affichées sont
    // formées des 4 premiers et 12 derniers caractères : leurs préfixes partiels
    // sont acceptés aussi, jusqu'à la référence entière (16 caractères).
    if normalized_id.starts_with(&normalized_query) {
        return true;
    }
    normalized_query.len() > 4
        && normalized_query.len() <= 16
        && normalized_id.starts_with(&normalized_query[..4])
        && normalized_id[20..].starts_with(&normalized_query[4..])
}

/// Quand plusieurs éléments correspondent à un nom, garde ceux qui portent exactement
/// le nom demandé, puis ceux qui ne diffèrent que par la casse, tant que cela en laisse
/// au moins un : « Algebre » désigne le cours « Algebre » plutôt que « Algèbre ».
/// Si plusieurs éléments restent à égalité, la référence reste ambiguë.
pub(super) fn prefer_closest_name<T>(
    matches: &mut Vec<T>,
    query: &str,
    names: impl Fn(&T) -> Vec<&str>,
) {
    let query = query.trim();
    let lowered = query.to_lowercase();
    let tiers: [&dyn Fn(&str) -> bool; 2] =
        [&|name| name.trim() == query, &|name| name.trim().to_lowercase() == lowered];
    for tier in tiers {
        if matches.len() < 2 {
            return;
        }
        let closest =
            matches.iter().map(|item| names(item).into_iter().any(tier)).collect::<Vec<_>>();
        if closest.iter().any(|flag| *flag) && closest.iter().any(|flag| !flag) {
            let mut flags = closest.into_iter();
            matches.retain(|_| flags.next().unwrap_or(false));
        }
    }
}
pub(super) fn ingest_outcome(registration: MaterialRegistration) -> IngestOutcome {
    IngestOutcome {
        material: registration.material,
        created: registration.created,
        session_linked: registration.session_linked,
        session_pages_updated: registration.session_pages_updated,
        session_pages: None,
        text_index_warning: None,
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
        "le cours `{}` est archivé : il est en lecture seule, aucun traitement n'est possible ; \
         rouvre-le avec `nemo course reopen <cours>`",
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
    AcademicYear::folder_key(value).unwrap_or_else(|| "item".to_owned())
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
    let Some(plain) = AcademicYear::folder_key(label) else {
        // Libellé sans lettre latine : la référence courte garde le dossier distinct,
        // sauf si le dossier `item` d'une année héritée existe déjà.
        return if legacy_exists("item") {
            "item".to_owned()
        } else {
            format!("item-{year_reference}")
        };
    };
    if !is_windows_reserved(&plain) || legacy_exists(&plain) {
        plain
    } else {
        format!("{plain}-{year_reference}")
    }
}

impl NemoApp {
    /// Dossier d'une année dans ce vault (voir [`year_directory_name`]). Quand une année
    /// plus ancienne (héritée) a déjà le même dossier, celle-ci reçoit sa référence
    /// courte : deux années ne partagent jamais un dossier.
    pub(super) fn year_directory(&self, label: &str, year_reference: &str) -> String {
        let name = year_directory_name(label, year_reference, |plain| {
            self.vault
                .resolve_relative(format!("academic-years/{plain}"))
                .is_ok_and(|path| path.is_dir())
        });
        let key_of =
            |value: &str| AcademicYear::folder_key(value).unwrap_or_else(|| "item".to_owned());
        if key_of(label) != name {
            return name;
        }
        let years = self.repository.list_years().unwrap_or_default();
        let Some(own) = years.iter().find(|year| year.id.short_ref() == year_reference) else {
            return name;
        };
        let older_twin = years.iter().any(|other| {
            other.id != own.id
                && key_of(&other.label) == name
                && (other.created_at, other.id.to_string()) < (own.created_at, own.id.to_string())
        });
        if older_twin { format!("{name}-{year_reference}") } else { name }
    }
}

impl NemoApp {
    /// Slug du cours (voir [`course_slug`]) : le nom simplifié, ou ce nom suivi de la
    /// référence courte quand il est vide, réservé ou déjà pris dans l'année. Un cours
    /// déjà nommé garde son slug quand le nom simplifié n'a pas changé.
    pub(super) fn unique_course_slug(&self, course: &Course) -> Result<String, AppError> {
        let siblings = self.repository.list_courses(Some(course.academic_year_id))?;
        Ok(course_slug(&course.name, &course.id.short_ref(), |candidate| {
            siblings.iter().any(|other| other.id != course.id && other.slug == candidate)
        }))
    }

    /// Slug de la notion (voir [`topic_slug`]), unique parmi les noms, slugs et alias
    /// des autres notions du cours.
    pub(super) fn unique_topic_slug(&self, topic: &Topic) -> Result<String, AppError> {
        self.unique_topic_slug_among(topic, &[])
    }

    /// Comme [`Self::unique_topic_slug`], en tenant aussi compte de notions pas encore
    /// créées (celles qu'un même lot de suggestions va créer avant celle-ci).
    pub(super) fn unique_topic_slug_among(
        &self,
        topic: &Topic,
        pending: &[Topic],
    ) -> Result<String, AppError> {
        let siblings = self.repository.list_topics(topic.course_id)?;
        Ok(topic_slug(&topic.name, &topic.id.short_ref(), |candidate| {
            siblings.iter().chain(pending).filter(|other| other.id != topic.id).any(|other| {
                std::iter::once(other.name.as_str())
                    .chain(std::iter::once(other.slug.as_str()))
                    .chain(other.aliases.iter().map(String::as_str))
                    .any(|term| term.to_lowercase() == candidate)
            })
        }))
    }

    /// Refuse un nom de cours déjà porté (casse ignorée) par un autre cours de l'année :
    /// seuls des noms différents qui se simplifient pareil reçoivent la référence courte.
    pub(super) fn ensure_course_name_free(&self, course: &Course) -> Result<(), AppError> {
        let wanted = course.name.trim().to_lowercase();
        let siblings = self.repository.list_courses(Some(course.academic_year_id))?;
        if let Some(other) = siblings
            .iter()
            .find(|other| other.id != course.id && other.name.trim().to_lowercase() == wanted)
        {
            return Err(CoreError::Conflict(format!(
                "le cours `{}` existe déjà dans cette année ; choisis un autre nom (`nemo course \
                 list` montre les cours, `nemo course rename <cours> <nom>` renomme l'existant)",
                other.name
            ))
            .into());
        }
        Ok(())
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

/// Slug ASCII d'un nom (`None` quand aucune lettre latine ni aucun chiffre ne
/// reste : noms japonais, grecs, symboles...).
pub(super) fn slug_base(value: &str) -> Option<String> {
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

    if slug.is_empty() { None } else { Some(slug) }
}

pub(super) fn slugify(value: &str) -> String {
    slug_base(value).unwrap_or_else(|| "cours".to_owned())
}

/// Nom de fichier (sans extension) d'un package : le slug du libellé exporté ; quand le
/// libellé n'a aucune lettre latine ni chiffre (nom japonais, grec...) ou donne un nom
/// réservé par Windows, la référence courte de l'élément exporté le distingue
/// (`package-01a1b163fd385b85`), comme pour les dossiers des cours.
pub(super) fn package_file_stem(label: &str, root_id: &str) -> String {
    match slug_base(label) {
        Some(base) if !is_windows_reserved(&base) => base,
        other => {
            let base = other.unwrap_or_else(|| "package".to_owned());
            match nemo_domain::short_ref_from_str(root_id) {
                Some(reference) => format!("{base}-{reference}"),
                None => format!("{base}-package"),
            }
        }
    }
}

/// Longueur maximale du slug d'un cours : il entre dans chaque chemin du cours, et
/// la référence courte garde le dossier unique.
const COURSE_SLUG_MAX_CHARS: usize = 40;

/// Slug d'un cours. Un nom sans lettre latine, un nom réservé par Windows (`aux`,
/// `com1`...) ou un slug déjà pris dans l'année reçoit la référence courte du cours
/// (`cours-01a1b163fd385b85`) ; sinon le slug est le nom simplifié, borné.
pub(super) fn course_slug(name: &str, reference: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = slug_base(name).map(|slug| {
        slug.chars()
            .take(COURSE_SLUG_MAX_CHARS)
            .collect::<String>()
            .trim_end_matches('-')
            .to_owned()
    });
    match base {
        Some(base) if !is_windows_reserved(&base) && !taken(&base) => base,
        other => format!("{}-{reference}", other.unwrap_or_else(|| "cours".to_owned())),
    }
}

/// Slug d'une notion, avec le même principe : la référence courte départage un
/// nom sans lettre latine ou un slug déjà porté par une autre notion du cours.
pub(super) fn topic_slug(name: &str, reference: &str, taken: impl Fn(&str) -> bool) -> String {
    match slug_base(name) {
        Some(base) if !taken(&base) => base,
        other => format!("{}-{reference}", other.unwrap_or_else(|| "notion".to_owned())),
    }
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
