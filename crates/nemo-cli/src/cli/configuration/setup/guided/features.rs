//! Sections transcription, audio, documents et premier cours du setup guidé.
use super::*;

use nemo_ai::{DiscoverySupport, DiscoveryTarget, ProviderDiscovery};
use nemo_app::external_resources::ResourceContext;
use nemo_app::voice_enhancement::VoiceEnhancementResourceState;
use nemo_core::{AsrEngineId, AsrModelId, VoiceEnhancementMethod, voice_enhancement_name};
use nemo_deps::ResourceId;

use crate::cli::hints;
use crate::cli::prompter::{Question, Refusal, Terminal, as_typed, ask};

fn engine_label(engine: AsrEngineId) -> &'static str {
    match engine {
        AsrEngineId::FasterWhisper => "faster-whisper (local)",
        AsrEngineId::WhisperCpp => "whisper.cpp (local)",
        AsrEngineId::Remote => "à distance (profil IA)",
    }
}

enum EngineChoice {
    Local(AsrEngineId),
    Remote,
    Keep,
}

pub(super) fn transcription_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let preferences = asr_preferences()?;
    let mut page = section_page(SetupSectionArg::Transcription, badge);
    page.add_paragraph(
        "Nemo change tes enregistrements en texte. En local, tout reste sur ton ordinateur et ne coûte rien, mais il faut télécharger un moteur et un modèle. À distance, un profil IA qui sait transcrire s'en charge.",
    );
    page.add_paragraph(
        "Dans nos mesures, faster-whisper était environ deux fois plus rapide que whisper.cpp, qui demandait moins de mémoire.",
    );
    let mut current = KeyValueGroup::with_title("Réglage actuel");
    current.add("Moteur", engine_label(preferences.default_engine));
    current.add("Modèle local", preferences.default_model.to_string());
    current.add("Langue", preferences.language.clone());
    page.add_key_values(current);
    emit_presentation(false, &page)?;

    let store = provider_config_store_in(&session.config_directory);
    let registry = load_provider_registry(&store)?;
    let remote_profiles: Vec<ProviderProfile> = registry
        .providers
        .iter()
        .filter(|profile| profile.kind.supports_audio_transcription())
        .cloned()
        .collect();
    let mut choices: Vec<(String, EngineChoice)> = vec![
        (
            "faster-whisper, en local (défaut)".to_owned(),
            EngineChoice::Local(AsrEngineId::FasterWhisper),
        ),
        ("whisper.cpp, en local".to_owned(), EngineChoice::Local(AsrEngineId::WhisperCpp)),
    ];
    if !remote_profiles.is_empty() {
        choices.push(("À distance, profil Gemini".to_owned(), EngineChoice::Remote));
    }
    choices.push((
        format!("Garder : {}", engine_label(preferences.default_engine)),
        EngineChoice::Keep,
    ));
    let labels: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
    let selected = prompt_function_key_choice("Moteur de transcription", &labels)?;

    let mut rows: Vec<(&str, String)> = Vec::new();
    let mut commands = Vec::new();
    let mut notes = Vec::new();
    match &choices[selected].1 {
        EngineChoice::Local(engine) => {
            let model = choose_local_model(*engine, preferences.default_model)?;
            apply_asr_engine(*engine)?;
            apply_default_model(&model.to_string())?;
            commands.push(hints::asr_engine_set(&engine.to_string()).to_string());
            commands.push(hints::asr_local_set_model(&model.to_string()).to_string());
            rows.push(("Moteur", engine_label(*engine).to_owned()));
            rows.push(("Modèle", model.to_string()));
            notes.push(plan_local_model(session, *engine, model)?);
        }
        EngineChoice::Remote => {
            let Some(profile) = choose_remote_profile(&remote_profiles)? else {
                return Ok(());
            };
            if !confirm_remote_transcription(&store, &registry, &profile)? {
                notes.push("Réglage du moteur inchangé.".to_owned());
            } else {
                if !profile.capabilities.contains(&AiCapability::Transcription) {
                    let mut registry = load_provider_registry(&store)?;
                    let declared = update_provider_registry(&store, &mut registry, |registry| {
                        let mut updated = registry
                            .get(&profile.id)
                            .cloned()
                            .with_context(|| format!("profil `{}` introuvable", profile.id))?;
                        if !updated.capabilities.contains(&AiCapability::Transcription) {
                            updated.capabilities.push(AiCapability::Transcription);
                        }
                        let declared: Vec<String> = updated
                            .capabilities
                            .iter()
                            .map(|capability| capability.as_str().to_owned())
                            .collect();
                        registry.upsert(updated)?;
                        Ok(declared)
                    })?;
                    let declared: Vec<&str> = declared.iter().map(String::as_str).collect();
                    commands
                        .push(hints::provider_set_capabilities(&profile.id, &declared).to_string());
                }
                apply_remote_provider(&profile.id)?;
                apply_asr_engine(AsrEngineId::Remote)?;
                commands.push(hints::asr_remote_set_provider(&profile.id).to_string());
                commands.push("nemo config asr engine set remote".to_owned());
                rows.push(("Moteur", engine_label(AsrEngineId::Remote).to_owned()));
                rows.push(("Profil", format!("{} ({})", profile.id, profile.model)));
            }
        }
        EngineChoice::Keep => {
            let engine = preferences.default_engine;
            rows.push(("Moteur", engine_label(engine).to_owned()));
            if engine.uses_local_model() {
                rows.push(("Modèle", preferences.default_model.to_string()));
                notes.push(plan_local_model(session, engine, preferences.default_model)?);
            }
        }
    }

    let language = prompt_language(&preferences.language)?;
    if language != preferences.language {
        commands.push(hints::asr_set_language(&language).to_string());
    }
    rows.push(("Langue", language.clone()));

    let updated = asr_preferences()?;
    session.note(
        "Transcription",
        if updated.default_engine.uses_local_model() {
            format!(
                "{} · modèle {} · langue {}",
                engine_label(updated.default_engine),
                updated.default_model,
                updated.language
            )
        } else {
            format!("{} · langue {}", engine_label(updated.default_engine), updated.language)
        },
    );
    emit_section_done(SetupSectionArg::Transcription, &rows, &commands, &notes)
}

/// Ajoute le modèle local aux téléchargements s'il manque ; retourne la note à afficher.
fn plan_local_model(
    session: &mut SetupSession,
    engine: AsrEngineId,
    model: AsrModelId,
) -> Result<String> {
    if asr_model_installed(engine, model)? {
        return Ok(format!("Le modèle {model} est déjà installé."));
    }
    session.add_download(&hints::asr_model_download(
        &model.to_string(),
        Some(&engine.to_string()),
        true,
    ));
    Ok(format!("Le modèle {model} sera téléchargé à la fin, avec le moteur s'il manque."))
}

fn choose_local_model(engine: AsrEngineId, current: AsrModelId) -> Result<AsrModelId> {
    let shipped = nemo_config::defaults().user_defaults.get("asr.default_model").cloned();
    let mut page = PresentationModel::with_title("Modèle de transcription");
    page.add_paragraph(
        "Plus le modèle est grand, plus il est fidèle, mais lent et lourd à télécharger. Dans nos mesures sur un cours enregistré en salle, medium a transcrit des passages entiers que small perdait, en un peu plus de deux fois plus de temps.",
    );
    emit_presentation(false, &page)?;
    let models = nemo_asr::logical_models();
    let mut labels = Vec::with_capacity(models.len());
    for model in models {
        let mut marks = Vec::new();
        if shipped.as_deref() == Some(model.to_string().as_str()) {
            marks.push("défaut de Nemo");
        }
        if model == current {
            marks.push("actuel");
        }
        if asr_model_installed(engine, model)? {
            marks.push("installé");
        }
        labels.push(if marks.is_empty() {
            model.to_string()
        } else {
            format!("{model} ({})", marks.join(", "))
        });
    }
    let selected = prompt_function_key_choice("Modèle local", &labels)?;
    models.get(selected).copied().context("modèle sélectionné indisponible")
}

fn choose_remote_profile(profiles: &[ProviderProfile]) -> Result<Option<ProviderProfile>> {
    match profiles {
        [] => Ok(None),
        [profile] => Ok(Some(profile.clone())),
        _ => {
            let labels: Vec<String> = profiles
                .iter()
                .map(|profile| format!("{} — {}", profile.id, profile.model))
                .collect();
            let selected = prompt_function_key_choice("Profil de transcription", &labels)?;
            Ok(profiles.get(selected).cloned())
        }
    }
}

/// Propose un test de transcription, son coût annoncé ; un échec demande confirmation.
fn confirm_remote_transcription(
    store: &AiConfigStore,
    registry: &ProviderRegistry,
    profile: &ProviderProfile,
) -> Result<bool> {
    let support = DiscoverySupport::for_kind(profile.kind);
    let question = format!(
        "Vérifier que {} transcrit, avec une seconde de silence ? {}",
        profile.model,
        cost_sentence(support.probe_cost, 1)
    );
    if !prompt_yes_no(&question)? {
        return Ok(true);
    }
    let target = DiscoveryTarget::from_profile(profile, &store.credential_resolver())
        .map_err(|error| discovery_error(error, KeyOwner::Profile(registry, profile)))?;
    let report = ProviderDiscovery::new(target)
        .map_err(anyhow::Error::from)?
        .probe(&profile.model, AiCapability::Transcription);
    let mut result = PresentationModel::with_title(format!("Test de {}", profile.model))
        .with_badge(PresentationBadge::info(outcome_status(&report.outcome)));
    result.add_paragraph(outcome_label(profile.kind, &report.outcome));
    if let Some(note) = redirect_note(&report.outcome, KeyOwner::Profile(registry, profile)) {
        result.add_paragraph(note);
    }
    emit_presentation(false, &result)?;
    if report.outcome.is_available() {
        return Ok(true);
    }
    prompt_yes_no("Le test n'a pas réussi. Choisir quand même ce profil pour transcrire ?")
}

fn prompt_language(current: &str) -> Result<String> {
    let language = ask(
        &mut Terminal,
        Question::with_default(
            "Langue parlée dans tes cours : fr, en… ou auto pour la détecter",
            current,
        ),
        |value| {
            let language = value.to_lowercase();
            nemo_core::validate_language(&language)
                .map(|()| language)
                .map_err(|error| Refusal::invalid(format!("{error} (par exemple fr ou auto)")))
        },
    )?;
    if language != current {
        apply_asr_value("asr.language", &language)?;
    }
    Ok(language)
}

pub(super) fn audio_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let preferences = audio_preferences()?;
    let mut page = section_page(SetupSectionArg::Audio, badge);
    page.add_paragraph(
        "Avant de transcrire, Nemo prépare l'audio : volume, fréquences de la voix, réduction du bruit de salle. Un débruiteur vocal peut s'y ajouter.",
    );
    page.add_paragraph(
        "Nemo est livré sans débruiteur : dans nos mesures sur des cours en salle, ses défauts gênaient davantage la transcription que le bruit lui-même. Garde-le pour un enregistrement très bruité.",
    );
    emit_presentation(false, &page)?;

    let current = preferences.voice_enhancement;
    page_note(
        "RNNoise est rapide ; DeepFilterNet3 a été environ dix fois plus lent dans nos mesures.",
    )?;
    let choices: [(String, Option<Option<VoiceEnhancementMethod>>); 4] = [
        ("Sans débruiteur (recommandé)".to_owned(), Some(None)),
        ("RNNoise".to_owned(), Some(Some(VoiceEnhancementMethod::Rnnoise))),
        ("DeepFilterNet3".to_owned(), Some(Some(VoiceEnhancementMethod::DeepFilter))),
        (format!("Garder : {}", enhancement_label(current)), None),
    ];
    let labels: Vec<String> = choices.iter().map(|(label, _)| label.clone()).collect();
    let selected = prompt_function_key_choice("Débruitage vocal", &labels)?;
    let method = choices[selected].1.unwrap_or(current);
    let mut commands = Vec::new();
    let mut notes = Vec::new();
    if method != current {
        apply_voice_enhancement(method)?;
        commands.push(hints::voice_enhancement_set(voice_enhancement_name(method)).to_string());
    }
    if let Some(method) = method
        && let Some(status) = voice_enhancement_status_of(method)?
    {
        let name = voice_enhancement_name(Some(method));
        match resource_action(status.state, name, &status.detail) {
            ResourceAction::Nothing => {}
            ResourceAction::Download(note) => {
                session.add_download(&hints::voice_enhancement_install(name, true));
                notes.push(note);
            }
            ResourceAction::Note(note) => notes.push(note),
        }
    }
    session.note("Débruitage vocal", enhancement_label(method));
    emit_section_done(
        SetupSectionArg::Audio,
        &[("Débruiteur", enhancement_label(method).to_owned())],
        &commands,
        &notes,
    )
}

/// Ce que le parcours guidé fait d'un débruiteur choisi, selon l'état de ses ressources.
#[derive(Debug, PartialEq, Eq)]
enum ResourceAction {
    Nothing,
    /// Mettre le téléchargement en file, avec la note à afficher.
    Download(String),
    /// Rien à télécharger : seulement une note.
    Note(String),
}

fn resource_action(
    state: VoiceEnhancementResourceState,
    name: &str,
    detail: &str,
) -> ResourceAction {
    match state {
        VoiceEnhancementResourceState::Installed => ResourceAction::Nothing,
        VoiceEnhancementResourceState::Missing | VoiceEnhancementResourceState::Damaged => {
            ResourceAction::Download(format!(
                "Les ressources de {name} seront téléchargées à la fin."
            ))
        }
        // Télécharger des ressources ne répare pas un FFmpeg qui ne sait pas les lire.
        VoiceEnhancementResourceState::Unusable => ResourceAction::Note(format!(
            "{name} est choisi mais inutilisable : {detail}. Corrige-le puis relance `nemo doctor`."
        )),
    }
}

fn enhancement_label(method: Option<VoiceEnhancementMethod>) -> &'static str {
    match method {
        None => "aucun",
        Some(VoiceEnhancementMethod::Rnnoise) => "RNNoise",
        Some(VoiceEnhancementMethod::DeepFilter) => "DeepFilterNet3",
    }
}

/// Paragraphe isolé, entre une page et sa question.
fn page_note(text: &str) -> Result<()> {
    let mut note = PresentationModel::new();
    note.add_paragraph(text);
    emit_presentation(false, &note)
}

pub(super) fn documents_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let mut page = section_page(SetupSectionArg::Documents, badge);
    page.add_paragraph(
        "Nemo lit le texte des PDF. Deux outils facultatifs élargissent ce qu'il sait faire : la lecture des pages scannées et la création de PDF.",
    );
    emit_presentation(false, &page)?;

    let ocr = prompt_yes_no(
        "Tes supports contiennent-ils des PDF scannés, des photos de pages ? Nemo les lit alors par OCR, avec Tesseract.",
    )?;
    let typst = prompt_yes_no(
        "Veux-tu que Nemo crée des PDF, comme des fiches de révision ? Il les met en page avec Typst.",
    )?;
    let context = ResourceContext::detect().context("détection de la plateforme")?;
    let inspector = context.inspector();
    let mut missing = Vec::new();
    let mut rows: Vec<(&str, String)> = Vec::new();
    let mut notes = Vec::new();
    for (wanted, id, label) in
        [(ocr, ResourceId::Tesseract, "OCR (Tesseract)"), (typst, ResourceId::Typst, "PDF (Typst)")]
    {
        if !wanted {
            rows.push((label, "non".to_owned()));
            continue;
        }
        if inspector.inspect(id).is_present() {
            rows.push((label, "oui, déjà installé".to_owned()));
        } else {
            missing.push(id.as_str());
            rows.push((label, "oui, téléchargé à la fin".to_owned()));
        }
    }
    let mut commands = Vec::new();
    if !missing.is_empty() {
        commands.push(hints::tools_install(&missing, false).to_string());
        session.add_download(&hints::tools_install(&missing, true));
    }
    if ocr {
        notes.push(
            "Pour lire un PDF scanné : `nemo extract <document> --ocr`. Tesseract a aussi besoin de ses données de langue ; `nemo doctor` vérifie qu'elles sont installées.".to_owned(),
        );
    }
    session.note(
        "Documents",
        match (ocr, typst) {
            (true, true) => "OCR et création de PDF",
            (true, false) => "OCR",
            (false, true) => "création de PDF",
            (false, false) => "texte des PDF seulement",
        },
    );
    emit_section_done(SetupSectionArg::Documents, &rows, &commands, &notes)
}

pub(super) fn first_course_section(session: &mut SetupSession, badge: &str) -> Result<()> {
    let mut page = section_page(SetupSectionArg::FirstCourse, badge);
    page.add_paragraph(
        "Nemo range tes cours par année, puis par cours et par séance. Tu peux créer ta première année et ton premier cours maintenant, ou plus tard avec `nemo year new` et `nemo course new`.",
    );
    let Some(app) = session.open_vault()? else {
        page.add_paragraph(
            "Aucun vault n'est encore configuré : crée-le d'abord avec `nemo setup --section vault`.",
        );
        return emit_presentation(false, &page);
    };
    let courses = app.list_courses(None)?;
    if !courses.is_empty() {
        page.add_paragraph(format!(
            "Ton vault contient déjà {} cours : rien à créer.",
            courses.len()
        ));
        return emit_presentation(false, &page);
    }
    emit_presentation(false, &page)?;
    if !prompt_yes_no("Créer ta première année et ton premier cours maintenant ?")? {
        return Ok(());
    }

    let mut commands = Vec::new();
    let years = app.list_years()?;
    let year = if years.is_empty() {
        let default_label = default_year_label();
        let label = ask(
            &mut Terminal,
            Question::with_default("Libellé de l'année", &default_label),
            as_typed,
        )?;
        let year = app
            .create_year_use_case(&CreateYearInput {
                label: label.trim().to_owned(),
                start_date: None,
                end_date: None,
                timezone: None,
            })?
            .data;
        commands.push(hints::year_new(&year.label).to_string());
        year
    } else {
        let labels: Vec<String> = years.iter().map(|year| year.label.clone()).collect();
        let selected = prompt_function_key_choice("Année du cours", &labels)?;
        years.get(selected).cloned().context("année sélectionnée indisponible")?
    };
    app.use_year_use_case(&UseYearInput { year_reference: year.id.to_string() })?;
    let name =
        ask(&mut Terminal, Question::required("Nom du cours, par exemple Algorithmes"), as_typed)?;
    let course = app
        .create_course_use_case(&CreateCourseInput {
            name: name.trim().to_owned(),
            year_reference: Some(year.id.to_string()),
        })?
        .data;
    app.use_reference_use_case(&UseReferenceInput { reference: course.id.to_string() })?;
    commands.push(hints::course_new(&course.name).to_string());
    session.note("Premier cours", format!("{} ({})", course.name, year.label));
    emit_section_done(
        SetupSectionArg::FirstCourse,
        &[("Année", year.label.clone()), ("Cours", course.name.clone())],
        &commands,
        &["C'est maintenant ton cours courant : `nemo session new` y crée la séance du jour."
            .to_owned()],
    )
}

/// Année académique la plus probable : celle qui a commencé à la rentrée d'août-septembre.
fn default_year_label() -> String {
    use chrono::Datelike;
    let today = Utc::now().date_naive();
    let start = if today.month() >= 8 { today.year() } else { today.year() - 1 };
    format!("{start}-{}", start + 1)
}

#[cfg(test)]
mod resource_action_tests {
    use super::*;

    #[test]
    fn only_missing_or_damaged_resources_queue_a_download() {
        use VoiceEnhancementResourceState::{Damaged, Installed, Missing, Unusable};
        assert_eq!(resource_action(Installed, "RNNoise", ""), ResourceAction::Nothing);
        for state in [Missing, Damaged] {
            assert!(matches!(resource_action(state, "RNNoise", ""), ResourceAction::Download(_)));
        }
        let ResourceAction::Note(note) = resource_action(Unusable, "RNNoise", "sans arnndn") else {
            panic!("un FFmpeg inutilisable ne met aucun téléchargement en file");
        };
        assert!(note.contains("sans arnndn") && note.contains("`nemo doctor`"));
    }
}
