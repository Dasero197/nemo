//! Unique point de sortie pour tous les messages produits par Nemo.
//!
//! Les commandes construisent des modèles de présentation ou fournissent du texte à cette
//! façade. Le rendu terminal et JSON est toujours délégué aux renderers de `nemo-core`.

use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use nemo_core::{
    BadgeTone, JsonRenderer, PresentationBadge, PresentationModel, PresentationRenderer,
    PresentationSection, PrettyRenderer,
};
use serde::Serialize;

#[derive(Clone, Copy)]
enum OutputStream {
    Stdout,
    Stderr,
}

/// Nature d'un événement destiné à l'interface, indépendamment de son producteur.
/// Les décisions de visibilité appartiennent exclusivement au renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresentationEventClass {
    Content,
    TaskStarted,
    TaskCompleted,
    Progress,
    Notification,
    Warning,
    Error,
    Result,
    Interaction,
}

impl PresentationEventClass {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::TaskStarted => "task_started",
            Self::TaskCompleted => "task_completed",
            Self::Progress => "progress",
            Self::Notification => "notification",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Result => "result",
            Self::Interaction => "interaction",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RendererOptions {
    pub(crate) quiet: bool,
}

#[derive(Debug, Clone, Copy)]
struct CliRenderer {
    options: RendererOptions,
}

impl CliRenderer {
    const fn new(options: RendererOptions) -> Self {
        Self { options }
    }

    const fn should_render(self, event: PresentationEventClass) -> bool {
        !self.options.quiet
            || matches!(
                event,
                PresentationEventClass::Content
                    | PresentationEventClass::TaskStarted
                    | PresentationEventClass::TaskCompleted
                    | PresentationEventClass::Warning
                    | PresentationEventClass::Error
                    | PresentationEventClass::Result
                    | PresentationEventClass::Interaction
            )
    }
}

static CLI_RENDERER: OnceLock<CliRenderer> = OnceLock::new();

/// Configure une seule fois le renderer CLI avant le dispatch des commandes.
pub(crate) fn initialize(options: RendererOptions) {
    let _ = CLI_RENDERER.set(CliRenderer::new(options));
}

/// Indique si l'entrée et la sortie standard permettent une interaction terminal.
/// Les détections TTY restent centralisées dans la façade CLI autorisée.
pub(crate) fn is_interactive_terminal() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// Couleurs sur la sortie standard : terminal, `TERM` utilisable et `NO_COLOR` absent.
pub(crate) fn stdout_color() -> bool {
    super::terminal::detect().stdout_color
}

/// Couleurs sur la sortie d'erreur : terminal, `TERM` utilisable et `NO_COLOR` absent.
pub(crate) fn stderr_color() -> bool {
    super::terminal::detect().stderr_color
}

/// Lignes réécrites sur place sur la sortie d'erreur : terminal dont `TERM` n'est pas `dumb`.
pub(crate) fn stderr_cursor_control() -> bool {
    super::terminal::detect().cursor_control
}

fn renderer() -> CliRenderer {
    CLI_RENDERER
        .get()
        .copied()
        .unwrap_or_else(|| CliRenderer::new(RendererOptions { quiet: false }))
}

/// Le renderer est l'unique autorité de visibilité pour les événements d'interface.
pub(crate) fn should_render(event: PresentationEventClass) -> bool {
    renderer().should_render(event)
}

pub(crate) fn write_stdout(arguments: fmt::Arguments<'_>, newline: bool) -> io::Result<()> {
    write_formatted(OutputStream::Stdout, arguments, newline)
}

pub(crate) fn write_stderr(arguments: fmt::Arguments<'_>, newline: bool) -> io::Result<()> {
    write_formatted(OutputStream::Stderr, arguments, newline)
}

fn write_formatted(
    stream: OutputStream,
    arguments: fmt::Arguments<'_>,
    newline: bool,
) -> io::Result<()> {
    let text = arguments.to_string();
    match stream {
        OutputStream::Stdout => {
            let stdout = io::stdout();
            let color = stdout_color();
            let mut lock = stdout.lock();
            render_paragraph_to(&mut lock, &text, newline, color)
        }
        OutputStream::Stderr => {
            let stderr = io::stderr();
            let color = stderr_color();
            let mut lock = stderr.lock();
            render_paragraph_to(&mut lock, &text, newline, color)
        }
    }
}

/// Renderer des sorties lisibles : les tableaux s'adaptent à la largeur du terminal quand la
/// sortie standard en est un ; redirigée, la sortie garde sa largeur naturelle.
fn pretty_renderer(color: bool) -> PrettyRenderer {
    PrettyRenderer::new(color).with_max_width(terminal_width())
}

fn terminal_width() -> Option<usize> {
    // Les tests écrivent dans des tampons : leur rendu ne dépend pas du terminal du poste.
    if cfg!(test) || !std::io::IsTerminal::is_terminal(&io::stdout()) {
        return None;
    }
    terminal_size::terminal_size().map(|(terminal_size::Width(width), _)| usize::from(width))
}

/// Rend un bloc de texte au moyen du même modèle et du même renderer Pretty que les résultats.
pub(crate) fn render_paragraph_to<W: Write>(
    writer: &mut W,
    text: &str,
    newline: bool,
    color: bool,
) -> io::Result<()> {
    let mut model = PresentationModel::new();
    model.add_paragraph(text.to_owned());
    let rendered = pretty_renderer(color).render(&model).unwrap_or_else(|never| match never {});
    write_rendered(writer, rendered, newline)
}

fn write_rendered<W: Write>(writer: &mut W, mut rendered: String, newline: bool) -> io::Result<()> {
    if !newline && rendered.ends_with('\n') {
        rendered.pop();
    }
    writer.write_all(rendered.as_bytes()).and_then(|()| writer.flush()).map_err(mark_output_error)
}

/// Cause portée par une erreur d'écriture `BrokenPipe` de la présentation : seule
/// une sortie fermée par son lecteur se tait, pas un tube cassé venu d'ailleurs
/// (connexion réseau, entrée d'un processus fils).
#[derive(Debug)]
pub(crate) struct OutputClosed;

impl fmt::Display for OutputClosed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("sortie fermée par son lecteur")
    }
}

impl std::error::Error for OutputClosed {}

/// Marque une erreur d'écriture de la présentation fermée par le lecteur.
fn mark_output_error(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::BrokenPipe {
        io::Error::new(io::ErrorKind::BrokenPipe, OutputClosed)
    } else {
        error
    }
}

/// Une erreur d'écriture de la présentation indique-t-elle une sortie fermée ?
pub(crate) fn is_output_closed(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<OutputClosed>())
}

/// Émet un modèle complet vers stdout. Le choix Pretty/JSON ne change pas le modèle métier.
pub(crate) fn emit_model(json: bool, model: &PresentationModel) -> Result<()> {
    if json && capture_json(model)? {
        return Ok(());
    }
    if !should_render(event_class_for_model(model)) {
        return Ok(());
    }
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    render_model_to(&mut lock, json, model, stdout_color())
}

thread_local! {
    /// Documents JSON retenus pendant une exécution par lots, au lieu d'être écrits.
    static JSON_CAPTURE: std::cell::RefCell<Option<Vec<serde_json::Value>>> =
        const { std::cell::RefCell::new(None) };
}

/// Retient un document JSON si une capture est en cours ; `true` s'il l'a été.
fn capture_json(model: &PresentationModel) -> Result<bool> {
    let capturing = JSON_CAPTURE.with(|capture| capture.borrow().is_some());
    if !capturing {
        return Ok(false);
    }
    let rendered = JsonRenderer::new(true).render(model)?;
    let value: serde_json::Value = serde_json::from_str(&rendered)?;
    JSON_CAPTURE.with(|capture| {
        if let Some(documents) = capture.borrow_mut().as_mut() {
            documents.push(value);
        }
    });
    Ok(true)
}

/// Exécute `run` en retenant les documents JSON qu'il émet sur la sortie
/// standard : une commande par lots les réunit en un seul document.
pub(crate) fn with_json_capture<T>(run: impl FnOnce() -> T) -> (T, Vec<serde_json::Value>) {
    let previous = JSON_CAPTURE.with(|capture| capture.replace(Some(Vec::new())));
    let result = run();
    let documents = JSON_CAPTURE.with(|capture| capture.replace(previous)).unwrap_or_default();
    (result, documents)
}

/// Émet un événement ou un modèle de diagnostic vers stderr.
pub(crate) fn emit_model_to_stderr(json: bool, model: &PresentationModel) -> Result<()> {
    if !should_render(event_class_for_model(model)) {
        return Ok(());
    }
    let stderr = io::stderr();
    let mut lock = stderr.lock();
    render_event_to(&mut lock, json, model, stderr_color())
}

/// Sérialise une donnée métier dans l'enveloppe de présentation commune et la rend une seule fois.
pub(crate) fn emit_data<T: Serialize + ?Sized>(
    json: bool,
    title: impl Into<String>,
    value: &T,
) -> Result<()> {
    let data = serde_json::to_value(value)?;
    let mut model = crate::presentation::presentation_model(&data);
    model.title = Some(title.into());
    emit_model(json, &model)
}

pub(crate) fn render_model_to<W: Write>(
    writer: &mut W,
    json: bool,
    model: &PresentationModel,
    color: bool,
) -> Result<()> {
    render_model_as(writer, json.then_some(JsonLayout::Indented), model, color)
}

/// Mise en forme d'un document JSON : les résultats sur stdout sont indentés pour la lecture,
/// les événements sur stderr tiennent sur une seule ligne (NDJSON : un document par ligne).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JsonLayout {
    Indented,
    SingleLine,
}

/// Rend un modèle en JSON (`layout` donné) ou en texte lisible (`None`), terminé par un saut de ligne.
fn render_model_as<W: Write>(
    writer: &mut W,
    layout: Option<JsonLayout>,
    model: &PresentationModel,
    color: bool,
) -> Result<()> {
    let rendered = match layout {
        Some(layout) => JsonRenderer::new(layout == JsonLayout::Indented).render(model)?,
        None => pretty_renderer(color).render(model).unwrap_or_else(|never| match never {}),
    };
    let written = writer
        .write_all(rendered.as_bytes())
        .and_then(|()| if rendered.ends_with('\n') { Ok(()) } else { writer.write_all(b"\n") })
        .and_then(|()| writer.flush());
    written.map_err(mark_output_error)?;
    Ok(())
}

/// Rend un événement destiné à stderr : en JSON, un document par ligne.
fn render_event_to<W: Write>(
    writer: &mut W,
    json: bool,
    model: &PresentationModel,
    color: bool,
) -> Result<()> {
    render_model_as(writer, json.then_some(JsonLayout::SingleLine), model, color)
}

/// Déduit la classe d'un modèle standard à partir de sa sémantique de présentation.
/// Les producteurs n'ont ainsi pas besoin de connaître la politique `--quiet`.
fn event_class_for_model(model: &PresentationModel) -> PresentationEventClass {
    if model.sections.iter().any(|section| matches!(section, PresentationSection::Interaction(_))) {
        return PresentationEventClass::Interaction;
    }

    match model.badge.as_ref().map(|badge| badge.tone) {
        Some(BadgeTone::Success) => PresentationEventClass::Result,
        Some(BadgeTone::Warning) => PresentationEventClass::Warning,
        Some(BadgeTone::Error) => PresentationEventClass::Error,
        // Les badges Info/Muted décrivent souvent un contenu métier (état, brouillon,
        // résultat à relire). Une notification n'est masquée que si elle est émise
        // explicitement avec PresentationEventClass::Notification.
        Some(BadgeTone::Info | BadgeTone::Muted | BadgeTone::Default) | None => {
            PresentationEventClass::Content
        }
    }
}

/// Construit un message d'interface sémantique, sans métadonnées de journalisation.
fn notice_model(message: &str, label: &str, tone: BadgeTone) -> PresentationModel {
    PresentationModel::with_title(message.to_owned())
        .with_badge(PresentationBadge::new(label.to_owned(), tone))
}

/// Émet un événement utilisateur persistant via le renderer central.
pub(crate) fn emit_notice_to_stderr(
    json: bool,
    event: PresentationEventClass,
    message: &str,
    label: &str,
    tone: BadgeTone,
) -> Result<()> {
    let model = notice_model(message, label, tone);
    emit_event_to_stderr(json, event, &model)
}

/// Émet un modèle selon sa nature sémantique ; le renderer applique notamment `--quiet`.
pub(crate) fn emit_event_to_stderr(
    json: bool,
    event: PresentationEventClass,
    model: &PresentationModel,
) -> Result<()> {
    if !should_render(event) {
        return Ok(());
    }
    let stderr = io::stderr();
    let mut lock = stderr.lock();
    render_event_to(&mut lock, json, model, stderr_color())
}

/// Affiche un état transitoire de progression via PrettyRenderer.
pub(crate) fn render_transient_progress_stderr(
    message: &str,
    label: &str,
    tone: BadgeTone,
    replace_line: bool,
) -> io::Result<()> {
    if !should_render(PresentationEventClass::Progress) {
        return Ok(());
    }
    let model = notice_model(message, label, tone);
    render_transient_model_stderr(&model, replace_line)
}

fn render_transient_model_stderr(model: &PresentationModel, replace_line: bool) -> io::Result<()> {
    let stderr = io::stderr();
    let live = stderr_cursor_control();
    if replace_line && !live {
        return Ok(());
    }
    let color = stderr_color();
    let mut lock = stderr.lock();
    write_transient_model(&mut lock, model, replace_line, live, color)
}

/// Nombre de questions qui tiennent actuellement le terminal : tant qu'il est non nul,
/// les états transitoires ne s'écrivent plus.
static TRANSIENT_PAUSES: AtomicUsize = AtomicUsize::new(0);

/// Garde qui suspend les états transitoires (la ligne de progression) tant qu'une
/// question attend sa réponse : sans elle, le prochain rafraîchissement efface la
/// question de l'écran. Les messages persistants restent affichés.
pub(crate) struct TransientPause(());

/// Suspend les états transitoires jusqu'à la libération de la garde retournée.
pub(crate) fn pause_transient_stderr() -> TransientPause {
    TRANSIENT_PAUSES.fetch_add(1, Ordering::SeqCst);
    // Attend la fin d'une trame déjà en cours d'écriture : elle tient le verrou.
    drop(io::stderr().lock());
    TransientPause(())
}

impl Drop for TransientPause {
    fn drop(&mut self) {
        TRANSIENT_PAUSES.fetch_sub(1, Ordering::SeqCst);
    }
}

fn write_transient_model<W: Write>(
    out: &mut W,
    model: &PresentationModel,
    replace_line: bool,
    live: bool,
    color: bool,
) -> io::Result<()> {
    if replace_line && TRANSIENT_PAUSES.load(Ordering::SeqCst) > 0 {
        return Ok(());
    }
    let mut rendered = pretty_renderer(color).render(model).unwrap_or_else(|never| match never {});
    while rendered.ends_with('\n') {
        rendered.pop();
    }
    if replace_line && live {
        out.write_all(b"\r\x1b[2K")?;
    }
    out.write_all(rendered.as_bytes())?;
    if !live {
        out.write_all(b"\n")?;
    }
    out.flush()
}

pub(crate) fn finish_transient_stderr() -> io::Result<()> {
    if !should_render(PresentationEventClass::Progress) {
        return Ok(());
    }
    if !stderr_cursor_control() {
        return Ok(());
    }
    let mut lock = io::stderr().lock();
    lock.write_all(b"\r\x1b[2K\n")?;
    lock.flush()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use nemo_core::{
        BadgeTone, KeyValueGroup, PresentationModel, PresentationRenderer, PrettyRenderer,
    };

    use super::{
        notice_model, pause_transient_stderr, render_model_to, render_paragraph_to,
        write_transient_model,
    };

    #[test]
    fn transient_frames_stay_silent_while_a_question_is_open()
    -> Result<(), Box<dyn std::error::Error>> {
        let model = notice_model("| One-Shot", "Digest", BadgeTone::Info);
        let mut before = Vec::new();
        write_transient_model(&mut before, &model, true, true, false)?;
        assert!(!before.is_empty());

        let pause = pause_transient_stderr();
        let mut during = Vec::new();
        write_transient_model(&mut during, &model, true, true, false)?;
        assert!(during.is_empty(), "le spinner a redessiné par-dessus la question");
        // Un message persistant reste affiché.
        let mut persistent = Vec::new();
        write_transient_model(&mut persistent, &model, false, true, false)?;
        assert!(!persistent.is_empty());

        drop(pause);
        let mut after = Vec::new();
        write_transient_model(&mut after, &model, true, true, false)?;
        assert!(!after.is_empty());
        Ok(())
    }

    #[test]
    fn pretty_output_has_exactly_one_terminal_newline() -> Result<(), Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        render_paragraph_to(&mut output, "invite", true, false)?;
        assert_eq!(String::from_utf8(output.into_inner())?, "invite\n");
        Ok(())
    }

    #[test]
    fn prompt_output_is_rendered_without_a_trailing_newline()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        render_paragraph_to(&mut output, "Nom > ", false, false)?;
        assert_eq!(String::from_utf8(output.into_inner())?, "Nom > ");
        Ok(())
    }

    #[test]
    fn json_output_always_uses_the_structured_presentation_envelope()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut model =
            PresentationModel::with_title("Cours").with_data(serde_json::json!({"id":"c1"}));
        let mut details = KeyValueGroup::with_title("Détails");
        details.add("Nom", "Bases de données");
        model.add_key_values(details);
        let mut output = Cursor::new(Vec::new());
        render_model_to(&mut output, true, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;
        assert_eq!(value["title"], "Cours");
        assert_eq!(value["data"]["id"], "c1");
        assert_eq!(value["sections"][0]["kind"], "key_values");
        Ok(())
    }

    #[test]
    fn json_events_on_stderr_are_one_document_per_line() -> Result<(), Box<dyn std::error::Error>> {
        let mut model = notice_model("Première ligne\nseconde ligne", "Info", BadgeTone::Info);
        model.add_paragraph("détail\nsur deux lignes");
        let mut output = Cursor::new(Vec::new());
        super::render_event_to(&mut output, true, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        assert_eq!(rendered.lines().count(), 1, "{rendered}");
        assert!(rendered.ends_with('\n'));
        let value: serde_json::Value = serde_json::from_str(rendered.trim_end())?;
        assert_eq!(value["badge"]["tone"], "info");

        // Les résultats sur stdout restent indentés.
        let mut indented = Cursor::new(Vec::new());
        render_model_to(&mut indented, true, &model, false)?;
        assert!(String::from_utf8(indented.into_inner())?.lines().count() > 1);
        Ok(())
    }

    #[test]
    fn notices_keep_their_semantic_badge_in_json_output() -> Result<(), Box<dyn std::error::Error>>
    {
        let model =
            notice_model("Une vérification est nécessaire", "Attention", BadgeTone::Warning);
        let mut output = Cursor::new(Vec::new());
        render_model_to(&mut output, true, &model, false)?;
        let rendered = String::from_utf8(output.into_inner())?;
        let value: serde_json::Value = serde_json::from_str(&rendered)?;

        assert_eq!(value["title"], "Une vérification est nécessaire");
        assert_eq!(value["badge"]["label"], "Attention");
        assert_eq!(value["badge"]["tone"], "warning");
        Ok(())
    }

    #[test]
    fn pretty_renderer_does_not_display_machine_data() {
        let model = PresentationModel::with_title("Données")
            .with_data(serde_json::json!({"secret":"hidden"}));
        let rendered = PrettyRenderer::new(false).render(&model).unwrap_or_default();
        assert!(!rendered.contains("hidden"));
    }

    #[test]
    fn presentation_models_are_classified_from_their_semantic_badges() {
        let warning = PresentationModel::with_title("Attention")
            .with_badge(nemo_core::PresentationBadge::warning("Attention"));
        let success = PresentationModel::with_title("Terminé")
            .with_badge(nemo_core::PresentationBadge::success("Terminé"));
        let informational_result = PresentationModel::with_title("À relire")
            .with_badge(nemo_core::PresentationBadge::info("À RELIRE"));
        let content = PresentationModel::with_title("Résultat");

        assert_eq!(super::event_class_for_model(&warning), super::PresentationEventClass::Warning);
        assert_eq!(super::event_class_for_model(&success), super::PresentationEventClass::Result);
        let informational_result_class = super::event_class_for_model(&informational_result);
        assert_eq!(informational_result_class, super::PresentationEventClass::Content);
        assert!(
            super::CliRenderer::new(super::RendererOptions { quiet: true })
                .should_render(informational_result_class)
        );
        assert_eq!(super::event_class_for_model(&content), super::PresentationEventClass::Content);
    }

    #[test]
    fn quiet_policy_is_applied_by_the_renderer_to_event_classes() {
        let renderer = super::CliRenderer::new(super::RendererOptions { quiet: true });

        for event in [
            super::PresentationEventClass::Content,
            super::PresentationEventClass::TaskStarted,
            super::PresentationEventClass::TaskCompleted,
            super::PresentationEventClass::Warning,
            super::PresentationEventClass::Error,
            super::PresentationEventClass::Result,
            super::PresentationEventClass::Interaction,
        ] {
            assert!(renderer.should_render(event), "{event:?} should remain visible");
        }

        for event in
            [super::PresentationEventClass::Progress, super::PresentationEventClass::Notification]
        {
            assert!(!renderer.should_render(event), "{event:?} should be hidden");
        }
    }

    #[test]
    fn normal_renderer_keeps_all_event_classes_visible() {
        let renderer = super::CliRenderer::new(super::RendererOptions { quiet: false });
        for event in [
            super::PresentationEventClass::Content,
            super::PresentationEventClass::TaskStarted,
            super::PresentationEventClass::TaskCompleted,
            super::PresentationEventClass::Progress,
            super::PresentationEventClass::Notification,
            super::PresentationEventClass::Warning,
            super::PresentationEventClass::Error,
            super::PresentationEventClass::Result,
            super::PresentationEventClass::Interaction,
        ] {
            assert!(renderer.should_render(event));
        }
    }
}
