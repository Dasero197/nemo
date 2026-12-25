//! Recherche unifiée : métadonnées des éléments du vault et texte indexé des documents.
//!
//! La correspondance, le classement et la pagination sont délégués à la crate primitive
//! `nemo-search`. Ce module construit seulement les candidats à partir du dépôt et
//! calcule leur proximité avec le contexte de travail.

use std::collections::{BTreeMap, HashMap};

use nemo_domain::{
    AcademicYear, Course, CourseId, Material, MediaKind, Session, SessionId, YearId,
};
use nemo_search::{Candidate, Field, Proximity, SearchQuery, interleave, paginate, rank};
use serde::{Deserialize, Serialize};

use super::*;

/// Nombre maximal d'extraits de contenu examinés par recherche.
const MAX_CONTENT_HITS: usize = 500;
/// Nombre de sélections récentes prises en compte pour la proximité.
const RECENT_SELECTIONS: usize = 20;

/// Type d'élément trouvé par `nemo search`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    /// Année académique.
    Year,
    /// Cours.
    Course,
    /// Séance.
    Session,
    /// Document (PDF, image, texte…).
    Document,
    /// Ressource audio.
    Audio,
    /// Extrait du texte indexé d'un document.
    Content,
}

impl SearchKind {
    /// Tous les types, dans l'ordre de présentation.
    pub const ALL: [Self; 6] =
        [Self::Year, Self::Course, Self::Session, Self::Document, Self::Audio, Self::Content];

    /// Valeur stable, identique à la sérialisation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Year => "year",
            Self::Course => "course",
            Self::Session => "session",
            Self::Document => "document",
            Self::Audio => "audio",
            Self::Content => "content",
        }
    }
}

/// Rattachement d'un résultat : année › cours › séance(s).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SearchContext {
    /// Identifiant de l'année.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year_id: Option<String>,
    /// Libellé de l'année.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    /// Identifiant du cours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub course_id: Option<String>,
    /// Nom du cours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub course: Option<String>,
    /// Identifiant de la première séance liée.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Titres des séances liées.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
}

impl SearchContext {
    /// Chemin lisible « année › cours › séance », vide pour une année.
    #[must_use]
    pub fn path(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(year) = &self.year {
            parts.push(year.clone());
        }
        if let Some(course) = &self.course {
            parts.push(course.clone());
        }
        match self.sessions.as_slice() {
            [] => {}
            [single] => parts.push(single.clone()),
            [first, rest @ ..] => parts.push(format!("{first} (+{})", rest.len())),
        }
        parts.join(" › ")
    }
}

/// Élément sélectionnable comme contexte de travail à partir d'un résultat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchSelection {
    /// Activer une année.
    Year(String),
    /// Sélectionner un cours ou une séance par son identifiant.
    Reference(String),
}

/// Résultat de recherche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchResultItem {
    /// Rang global, à partir de 1, stable d'une page à l'autre pour une même requête.
    pub rank: usize,
    /// Type d'élément.
    pub kind: SearchKind,
    /// Identifiant complet.
    pub id: String,
    /// Slug, pour un cours.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// Nom, titre ou libellé.
    pub name: String,
    /// Précision propre au type : période, date, extension ou extrait.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Rattachement.
    pub context: SearchContext,
    /// Proximité avec le contexte de travail.
    pub proximity: Proximity,
    /// Score de correspondance des métadonnées ; absent pour un extrait de contenu.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<u32>,
    /// Origine d'un extrait de contenu : `material`, `extraction`, `transcript` ou `note`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// État d'une séance (valeur stable, par exemple `archived`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl SearchResultItem {
    /// Élément à sélectionner pour faire de ce résultat le contexte de travail.
    ///
    /// Pour un document, un audio ou un extrait : sa séance si elle existe, sinon son cours.
    #[must_use]
    pub fn selection(&self) -> Option<SearchSelection> {
        match self.kind {
            SearchKind::Year => Some(SearchSelection::Year(self.id.clone())),
            SearchKind::Course | SearchKind::Session => {
                Some(SearchSelection::Reference(self.id.clone()))
            }
            SearchKind::Document | SearchKind::Audio | SearchKind::Content => self
                .context
                .session_id
                .clone()
                .or_else(|| self.context.course_id.clone())
                .map(SearchSelection::Reference),
        }
    }
}

/// Compte rendu de la reconstruction de l'index de recherche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchIndexRebuild {
    /// Documents présents dans l'index reconstruit.
    pub documents: usize,
    /// Documents dont l'original n'a pas pu être lu, avec la cause.
    pub unindexed: Vec<String>,
    /// Textes dont seul le nom est indexé (encodage inconnu, fichier trop gros), avec la cause.
    pub text_not_indexed: Vec<String>,
}

/// Page de résultats d'une recherche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchResults {
    /// Requête telle que saisie.
    pub query: String,
    /// Types interrogés.
    pub kinds: Vec<SearchKind>,
    /// Page courante, à partir de 1.
    pub page: usize,
    /// Taille de page.
    pub per_page: usize,
    /// Nombre total de résultats.
    pub total: usize,
    /// Nombre total de pages.
    pub total_pages: usize,
    /// Nombre total de résultats par type, toutes pages confondues.
    pub counts: BTreeMap<SearchKind, usize>,
    /// Résultats de la page, dans l'ordre global.
    pub items: Vec<SearchResultItem>,
}

/// Position d'un élément dans la hiérarchie, pour calculer sa proximité.
#[derive(Debug, Clone, Default)]
struct Lineage {
    year: Option<YearId>,
    course: Option<CourseId>,
    sessions: Vec<SessionId>,
}

struct Proximities {
    context: CurrentContext,
    context_year: Option<YearId>,
    recent_courses: Vec<CourseId>,
    recent_sessions: Vec<SessionId>,
}

impl Proximities {
    fn of(&self, lineage: &Lineage) -> Proximity {
        let in_context = if let Some(course) = self.context.course_id {
            lineage.course == Some(course)
                || (lineage.course.is_none() && lineage.year == self.context_year)
        } else {
            self.context_year.is_some() && lineage.year == self.context_year
        };
        if in_context {
            return Proximity::Context;
        }
        let recent = lineage.course.is_some_and(|course| self.recent_courses.contains(&course))
            || lineage.sessions.iter().any(|session| self.recent_sessions.contains(session));
        if recent { Proximity::Recent } else { Proximity::Other }
    }
}

/// Données chargées une fois pour toute la recherche.
struct Catalog {
    years: HashMap<YearId, AcademicYear>,
    courses: HashMap<CourseId, Course>,
    sessions: HashMap<SessionId, Session>,
    material_sessions: HashMap<String, Vec<SessionId>>,
    materials: Vec<Material>,
}

impl Catalog {
    fn course_context(&self, course: &Course) -> SearchContext {
        let year = self.years.get(&course.academic_year_id);
        SearchContext {
            year_id: Some(course.academic_year_id.to_string()),
            year: year.map(|year| year.label.clone()),
            course_id: Some(course.id.to_string()),
            course: Some(course.name.clone()),
            ..SearchContext::default()
        }
    }

    fn material_context(&self, material: &Material) -> (SearchContext, Lineage) {
        let session_ids =
            self.material_sessions.get(&material.id.to_string()).cloned().unwrap_or_default();
        let course = self.courses.get(&material.course_id);
        let mut context = course.map(|course| self.course_context(course)).unwrap_or_default();
        context.session_id = session_ids.first().map(ToString::to_string);
        context.sessions = session_ids
            .iter()
            .filter_map(|id| self.sessions.get(id))
            .map(|session| session.title.clone())
            .collect();
        let lineage = Lineage {
            year: course.map(|course| course.academic_year_id),
            course: Some(material.course_id),
            sessions: session_ids,
        };
        (context, lineage)
    }
}

fn context_fields(context: &SearchContext) -> Vec<Field> {
    let mut fields = Vec::new();
    fields.extend(context.year.iter().cloned().map(Field::context));
    fields.extend(context.course.iter().cloned().map(Field::context));
    fields.extend(context.sessions.iter().cloned().map(Field::context));
    fields
}

fn extension(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

fn item(
    kind: SearchKind,
    id: String,
    name: String,
    detail: Option<String>,
    context: SearchContext,
) -> SearchResultItem {
    SearchResultItem {
        rank: 0,
        kind,
        id,
        slug: None,
        name,
        detail,
        context,
        proximity: Proximity::Other,
        score: None,
        source: None,
        status: None,
    }
}

impl NemoApp {
    /// Interroge directement l'index plein texte, pour vérifier l'indexation dans les tests.
    #[cfg(test)]
    pub(crate) fn find(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, AppError> {
        Ok(self.search_repository.search_documents(query, limit)?)
    }

    /// Réindexe les ressources présentes dans le vault, puis reconstruit la projection FTS5.
    /// Cette commande permet aussi d'ajouter à l'index les ressources importées avant la Phase 1.
    pub fn rebuild_search_index(&self) -> Result<usize, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.rebuild_search_index_with_progress(&mut no_progress).map(|report| report.documents)
    }

    /// Reconstruit l'index en signalant l'avancement sans modifier la sémantique de l'indexation.
    pub fn rebuild_search_index_with_progress(
        &self,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<SearchIndexRebuild, AppError> {
        let _activity = nemo_shutdown::activity("reconstruction de l'index de recherche");
        let shutdown = nemo_shutdown::token();
        let materials = self.repository.list_materials(None)?;
        let total = materials.len();
        let mut unindexed = Vec::new();
        let mut text_not_indexed = Vec::new();
        for (index, material) in materials.iter().enumerate() {
            if shutdown.is_requested() {
                // Chaque document est indexé dans sa propre transaction : l'index
                // reste cohérent et `nemo index rebuild` le complète plus tard.
                return Err(CoreError::Conflict(
                    "arrêt demandé : reconstruction de l'index interrompue".to_owned(),
                )
                .into());
            }
            // Le contenu des documents volontairement retirés reste la projection
            // canonique de recherche ; ne pas le remplacer par le seul titre.
            if material.original_removed {
                progress(ExecutionProgress::percentage(
                    u8::try_from(
                        (index + 1).saturating_mul(90).checked_div(total).unwrap_or(90).min(90),
                    )
                    .unwrap_or(90),
                    format!(
                        "Conservation de l'index de {} ({}/{})",
                        material.original_name,
                        index + 1,
                        total
                    ),
                ));
                continue;
            }
            // Un original absent ou illisible ne doit pas empêcher d'indexer les autres :
            // le document est nommé dans le compte rendu final.
            let stored_path = self.vault.resolve_relative(&material.stored_path);
            let indexed_one = match &stored_path {
                Ok(path) => self.index_material(material, path),
                Err(_) => {
                    Err(CoreError::Persistence("chemin de l'original invalide".to_owned()).into())
                }
            };
            if let Ok(Some(note)) = &indexed_one {
                text_not_indexed.push(note.clone());
            }
            if let Err(error) = indexed_one {
                tracing::warn!(material = %material.id, %error, "document non indexé");
                let missing = stored_path.as_ref().map_or(true, |path| !path.exists());
                unindexed.push(format!(
                    "{} ({})",
                    material.original_name,
                    if missing { "original absent" } else { "original illisible" }
                ));
            }
            let percent = u8::try_from(
                (index + 1).saturating_mul(90).checked_div(total).unwrap_or(90).min(90),
            )
            .unwrap_or(90);
            progress(ExecutionProgress::percentage(
                percent,
                format!("Indexation de {} ({}/{})", material.original_name, index + 1, total),
            ));
        }
        let documents = self.search_repository.rebuild_search_index()?;
        progress(ExecutionProgress::percentage(100, "Index de recherche reconstruit"));
        Ok(SearchIndexRebuild { documents, unindexed, text_not_indexed })
    }

    /// Cas d'usage typé de reconstruction complète de l'index local.
    #[tracing::instrument(skip_all, fields(operation = "search.rebuild"))]
    pub fn rebuild_search_index_use_case(
        &self,
        _input: &crate::RebuildSearchIndexInput,
    ) -> Result<ApplicationResult<SearchIndexRebuild>, AppError> {
        let mut no_progress = |_event: ExecutionProgress| {};
        self.rebuild_search_index_use_case_with_progress(_input, &mut no_progress)
    }

    /// Cas d'usage typé de reconstruction avec événements de progression.
    #[tracing::instrument(skip_all, fields(operation = "search.rebuild"))]
    pub fn rebuild_search_index_use_case_with_progress(
        &self,
        _input: &crate::RebuildSearchIndexInput,
        progress: &mut ProgressCallback<'_>,
    ) -> Result<ApplicationResult<SearchIndexRebuild>, AppError> {
        progress(ExecutionProgress::activity("Préparation de l'index de recherche"));
        let report = self.rebuild_search_index_with_progress(progress)?;
        let warning = (!report.unindexed.is_empty()).then(|| {
            format!(
                "{} document(s) non indexé(s) : {} ; vérifie les fichiers avec `nemo doctor --full`",
                report.unindexed.len(),
                report.unindexed.join(", ")
            )
        });
        let text_notes = report.text_not_indexed.clone();
        let mut result = ApplicationResult::ok(report);
        if let Some(warning) = warning {
            result = result.with_warning(warning);
        }
        for note in text_notes {
            result = result.with_warning(note);
        }
        Ok(result)
    }

    /// Indexe le nom d'une ressource et, pour un texte, son contenu. Renvoie la raison pour
    /// laquelle le contenu d'un texte n'a pas pu l'être (encodage inconnu, fichier trop gros).
    ///
    /// Seuls le nom et le texte entrent dans l'index : les étiquettes internes (`text`,
    /// `exercise`...) feraient trouver des documents par des mots qu'ils ne contiennent pas.
    pub(super) fn index_material(
        &self,
        material: &Material,
        stored_path: &Path,
    ) -> Result<Option<String>, AppError> {
        const MAX_INDEXED_TEXT_BYTES: u64 = 2 * 1024 * 1024;
        let mut content = material.original_name.clone();
        let mut not_indexed = None;
        // Un fichier au nom de texte que l'inspection n'a pas reconnu (latin-1, UTF-16...) est
        // aussi examiné : son contenu doit être indexé, ou son absence signalée.
        const TEXT_EXTENSIONS: [&str; 9] =
            ["txt", "text", "md", "markdown", "csv", "tsv", "tex", "rst", "log"];
        let text_like = material.media_kind == MediaKind::Text
            || (material.media_kind == MediaKind::Other
                && extension(&material.original_name)
                    .is_some_and(|extension| TEXT_EXTENSIONS.contains(&extension.as_str())));
        if text_like {
            if material.size_bytes > MAX_INDEXED_TEXT_BYTES {
                not_indexed = Some("il dépasse 2 Mio".to_owned());
            } else {
                let bytes = std::fs::read(stored_path).map_err(|error| {
                    CoreError::Persistence(format!(
                        "lecture du texte à indexer de {} : {error}",
                        material.original_name
                    ))
                })?;
                match std::str::from_utf8(&bytes).ok().filter(|text| !text.contains('\0')) {
                    Some(text) => {
                        content.push('\n');
                        content.push_str(text);
                    }
                    None => {
                        not_indexed = Some(
                            "il n'est pas encodé en UTF-8 ; enregistre-le en UTF-8 puis importe-le à nouveau"
                                .to_owned(),
                        );
                    }
                }
            }
        }
        self.search_repository.index_document(
            "material",
            &material.id.to_string(),
            &material.original_name,
            &content,
        )?;
        Ok(not_indexed.map(|reason| {
            format!(
                "le texte de `{}` n'est pas indexé : {reason} ; la recherche ne trouvera que son nom",
                material.original_name
            )
        }))
    }

    /// Cas d'usage typé de recherche unifiée.
    #[tracing::instrument(skip_all, fields(operation = "search.search"))]
    pub fn search_use_case(
        &self,
        input: &crate::SearchInput,
    ) -> Result<ApplicationResult<SearchResults>, AppError> {
        self.search(input).map(ApplicationResult::ok)
    }

    /// Recherche les années, cours, séances, documents et audios par leurs métadonnées, et
    /// les documents par leur texte indexé.
    ///
    /// Sans filtre de type, chaque type est classé séparément, puis les listes sont
    /// mélangées tour à tour pour qu'une page contienne un peu de chaque type.
    pub fn search(&self, input: &crate::SearchInput) -> Result<SearchResults, AppError> {
        if !(1..=100).contains(&input.limit) {
            return Err(CoreError::Conflict(
                "la limite de recherche doit être comprise entre 1 et 100".to_owned(),
            )
            .into());
        }
        let query = SearchQuery::parse(&input.query)?;
        let kinds: Vec<SearchKind> = if input.kinds.is_empty() {
            SearchKind::ALL.to_vec()
        } else {
            SearchKind::ALL.into_iter().filter(|kind| input.kinds.contains(kind)).collect()
        };
        let catalog = self.search_catalog()?;
        let proximities = self.search_proximities(&catalog)?;

        let mut groups: Vec<Vec<SearchResultItem>> = Vec::with_capacity(kinds.len());
        for kind in &kinds {
            let group = if *kind == SearchKind::Content {
                self.content_results(&query, &catalog, &proximities)?
            } else {
                metadata_results(*kind, &query, &catalog, &proximities)
            };
            groups.push(group);
        }
        let mut counts = BTreeMap::new();
        for (kind, group) in kinds.iter().zip(&groups) {
            counts.insert(*kind, group.len());
        }
        let mut ordered = interleave(groups);
        for (index, result) in ordered.iter_mut().enumerate() {
            result.rank = index + 1;
        }
        let page = paginate(ordered, input.page, input.limit)?;
        Ok(SearchResults {
            query: input.query.trim().to_owned(),
            kinds,
            page: page.page,
            per_page: page.per_page,
            total: page.total,
            total_pages: page.total_pages,
            counts,
            items: page.items,
        })
    }

    fn search_catalog(&self) -> Result<Catalog, AppError> {
        let years: HashMap<YearId, AcademicYear> =
            self.repository.list_years()?.into_iter().map(|year| (year.id, year)).collect();
        let courses: HashMap<CourseId, Course> = self
            .repository
            .list_courses(None)?
            .into_iter()
            .map(|course| (course.id, course))
            .collect();
        let sessions: HashMap<SessionId, Session> = self
            .repository
            .list_sessions(None)?
            .into_iter()
            .map(|session| (session.id, session))
            .collect();
        let mut ordered_sessions: Vec<&Session> = sessions.values().collect();
        ordered_sessions.sort_by_key(|session| (session.session_date, session.id.to_string()));
        let mut material_sessions: HashMap<String, Vec<SessionId>> = HashMap::new();
        for session in ordered_sessions {
            for material in self.repository.list_session_materials(session.id)? {
                material_sessions.entry(material.id.to_string()).or_default().push(session.id);
            }
        }
        let materials = self.repository.list_materials(None)?;
        Ok(Catalog { years, courses, sessions, material_sessions, materials })
    }

    fn search_proximities(&self, catalog: &Catalog) -> Result<Proximities, AppError> {
        let context = self.repository.current_context()?;
        let context_year = context.academic_year_id.or_else(|| {
            context
                .course_id
                .and_then(|course| catalog.courses.get(&course))
                .map(|course| course.academic_year_id)
        });
        let mut recent_courses = Vec::new();
        let mut recent_sessions = Vec::new();
        for selection in self.repository.recent_selections(RECENT_SELECTIONS)? {
            match selection {
                SelectedReference::Course(course) => recent_courses.push(course),
                SelectedReference::Session(session) => recent_sessions.push(session),
            }
        }
        Ok(Proximities { context, context_year, recent_courses, recent_sessions })
    }

    fn content_results(
        &self,
        query: &SearchQuery,
        catalog: &Catalog,
        proximities: &Proximities,
    ) -> Result<Vec<SearchResultItem>, AppError> {
        let hits =
            self.search_repository.search_documents(&query.terms().join(" "), MAX_CONTENT_HITS)?;
        let materials: HashMap<String, &Material> =
            catalog.materials.iter().map(|material| (material.id.to_string(), material)).collect();
        let mut results: Vec<SearchResultItem> = hits
            .into_iter()
            .map(|hit| {
                let material = hit.material_id.as_ref().and_then(|id| materials.get(id));
                let (context, lineage) =
                    material.map(|material| catalog.material_context(material)).unwrap_or_default();
                // Un extrait se réutilise par sa ressource ; à défaut, par sa cible indexée.
                let id = hit.material_id.clone().unwrap_or(hit.id);
                let mut result =
                    item(SearchKind::Content, id, hit.title, Some(hit.snippet), context);
                result.proximity = proximities.of(&lineage);
                result.source = Some(hit.target_type);
                result
            })
            .collect();
        // Le tri est stable : l'ordre de pertinence FTS5 est conservé dans chaque niveau.
        results.sort_by_key(|result| result.proximity);
        Ok(results)
    }
}

fn metadata_results(
    kind: SearchKind,
    query: &SearchQuery,
    catalog: &Catalog,
    proximities: &Proximities,
) -> Vec<SearchResultItem> {
    let candidates: Vec<Candidate<SearchResultItem>> = match kind {
        SearchKind::Year => year_candidates(catalog, proximities),
        SearchKind::Course => course_candidates(catalog, proximities),
        SearchKind::Session => session_candidates(catalog, proximities),
        SearchKind::Document | SearchKind::Audio => material_candidates(kind, catalog, proximities),
        SearchKind::Content => Vec::new(),
    };
    rank(query, candidates)
        .into_iter()
        .map(|ranked| {
            let mut result = ranked.payload;
            result.proximity = ranked.proximity;
            result.score = Some(ranked.score);
            result
        })
        .collect()
}

fn year_candidates(
    catalog: &Catalog,
    proximities: &Proximities,
) -> Vec<Candidate<SearchResultItem>> {
    let mut years: Vec<&AcademicYear> = catalog.years.values().collect();
    years.sort_by(|left, right| right.label.cmp(&left.label));
    years
        .into_iter()
        .map(|year| {
            let period = match (year.start_date, year.end_date) {
                (Some(start), Some(end)) => Some(format!("{start} → {end}")),
                _ => None,
            };
            let lineage = Lineage { year: Some(year.id), ..Lineage::default() };
            let mut fields = vec![Field::primary(year.label.clone())];
            fields.extend(period.iter().cloned().map(Field::secondary));
            Candidate {
                payload: item(
                    SearchKind::Year,
                    year.id.to_string(),
                    year.label.clone(),
                    period,
                    SearchContext::default(),
                ),
                fields,
                proximity: proximities.of(&lineage),
                recency: year.created_at.timestamp(),
            }
        })
        .collect()
}

fn course_candidates(
    catalog: &Catalog,
    proximities: &Proximities,
) -> Vec<Candidate<SearchResultItem>> {
    let mut courses: Vec<&Course> = catalog.courses.values().collect();
    courses.sort_by(|left, right| left.name.cmp(&right.name));
    courses
        .into_iter()
        .map(|course| {
            let mut context = catalog.course_context(course);
            let lineage = Lineage {
                year: Some(course.academic_year_id),
                course: Some(course.id),
                sessions: Vec::new(),
            };
            let mut fields =
                vec![Field::primary(course.name.clone()), Field::primary(course.slug.clone())];
            fields.extend(context.year.iter().cloned().map(Field::context));
            // Le cours est le résultat lui-même : son nom ne se répète pas dans le contexte.
            context.course = None;
            context.course_id = None;
            let mut payload = item(
                SearchKind::Course,
                course.id.to_string(),
                course.name.clone(),
                Some(course.status.as_str().to_owned()),
                context,
            );
            payload.slug = Some(course.slug.clone());
            Candidate {
                payload,
                fields,
                proximity: proximities.of(&lineage),
                recency: course.updated_at.timestamp(),
            }
        })
        .collect()
}

fn session_candidates(
    catalog: &Catalog,
    proximities: &Proximities,
) -> Vec<Candidate<SearchResultItem>> {
    let mut sessions: Vec<&Session> = catalog.sessions.values().collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.session_date));
    sessions
        .into_iter()
        .map(|session| {
            let course = catalog.courses.get(&session.course_id);
            let context = course.map(|course| catalog.course_context(course)).unwrap_or_default();
            let lineage = Lineage {
                year: course.map(|course| course.academic_year_id),
                course: Some(session.course_id),
                sessions: vec![session.id],
            };
            let date = session.session_date.to_string();
            let mut fields =
                vec![Field::primary(session.title.clone()), Field::secondary(date.clone())];
            fields.extend(context_fields(&context));
            let mut payload = item(
                SearchKind::Session,
                session.id.to_string(),
                session.title.clone(),
                Some(date),
                context,
            );
            payload.status = Some(session.status.as_str().to_owned());
            Candidate {
                payload,
                fields,
                proximity: proximities.of(&lineage),
                recency: session.updated_at.timestamp(),
            }
        })
        .collect()
}

fn material_candidates(
    kind: SearchKind,
    catalog: &Catalog,
    proximities: &Proximities,
) -> Vec<Candidate<SearchResultItem>> {
    catalog
        .materials
        .iter()
        .filter(|material| (material.media_kind == MediaKind::Audio) == (kind == SearchKind::Audio))
        .map(|material| {
            let (context, lineage) = catalog.material_context(material);
            let extension = extension(&material.original_name);
            let mut fields = vec![
                Field::primary(material.original_name.clone()),
                Field::secondary(material.media_kind.as_str()),
            ];
            fields.extend(extension.iter().cloned().map(Field::secondary));
            fields.extend(context_fields(&context));
            Candidate {
                payload: item(
                    kind,
                    material.id.to_string(),
                    material.original_name.clone(),
                    extension,
                    context,
                ),
                fields,
                proximity: proximities.of(&lineage),
                recency: material.created_at.timestamp(),
            }
        })
        .collect()
}
