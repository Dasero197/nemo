//! Unique point de sortie pour tous les messages produits par Nemo.
//!
//! Les commandes construisent des modèles de présentation ou fournissent du texte à cette
//! façade. Le rendu terminal et JSON est toujours délégué aux renderers de `nemo-core`.

use std::fmt;
use std::io::{self, IsTerminal, Write};

use anyhow::Result;
use nemo_core::{JsonRenderer, PresentationModel, PresentationRenderer, PrettyRenderer};
use serde::Serialize;

#[derive(Clone, Copy)]
enum OutputStream {
    Stdout,
    Stderr,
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
            let color = stdout.is_terminal();
            let mut lock = stdout.lock();
            render_paragraph_to(&mut lock, &text, newline, color)
        }
        OutputStream::Stderr => {
            let stderr = io::stderr();
            let color = stderr.is_terminal();
            let mut lock = stderr.lock();
            render_paragraph_to(&mut lock, &text, newline, color)
        }
    }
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
    let rendered = PrettyRenderer::new(color)
        .render(&model)
        .unwrap_or_else(|never| match never {});
    write_rendered(writer, rendered, newline)
}

fn write_rendered<W: Write>(writer: &mut W, mut rendered: String, newline: bool) -> io::Result<()> {
    if !newline && rendered.ends_with('\n') {
        rendered.pop();
    }
    writer.write_all(rendered.as_bytes())?;
    writer.flush()
}

/// Émet un modèle complet vers stdout. Le choix Pretty/JSON ne change pas le modèle métier.
pub(crate) fn emit_model(json: bool, model: &PresentationModel) -> Result<()> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    render_model_to(&mut lock, json, model, stdout.is_terminal())
}

/// Émet un événement ou un modèle de diagnostic vers stderr.
pub(crate) fn emit_model_to_stderr(json: bool, model: &PresentationModel) -> Result<()> {
    let stderr = io::stderr();
    let mut lock = stderr.lock();
    render_model_to(&mut lock, json, model, stderr.is_terminal())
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
    let rendered = if json {
        JsonRenderer::new(true).render(model)?
    } else {
        PrettyRenderer::new(color)
            .render(model)
            .unwrap_or_else(|never| match never {})
    };
    writer.write_all(rendered.as_bytes())?;
    if !rendered.ends_with('\n') {
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}

/// Affiche une progression transitoire. Seuls les caractères de contrôle de curseur sont écrits
/// ici ; le contenu visible est rendu par `PrettyRenderer`.
pub(crate) fn render_transient_stderr(message: &str, replace_line: bool) -> io::Result<()> {
    let stderr = io::stderr();
    if replace_line && !stderr.is_terminal() {
        return Ok(());
    }
    let color = stderr.is_terminal();
    let mut lock = stderr.lock();
    let mut model = PresentationModel::new();
    model.add_paragraph(message.to_owned());
    let mut rendered = PrettyRenderer::new(color)
        .render(&model)
        .unwrap_or_else(|never| match never {});
    if rendered.ends_with('\n') {
        rendered.pop();
    }
    if replace_line && stderr.is_terminal() {
        lock.write_all(b"\r\x1b[2K")?;
    }
    lock.write_all(rendered.as_bytes())?;
    if !stderr.is_terminal() {
        lock.write_all(b"\n")?;
    }
    lock.flush()
}

pub(crate) fn finish_transient_stderr() -> io::Result<()> {
    let stderr = io::stderr();
    if !stderr.is_terminal() {
        return Ok(());
    }
    let mut lock = stderr.lock();
    lock.write_all(b"\r\x1b[2K\n")?;
    lock.flush()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use nemo_core::{KeyValueGroup, PresentationModel, PresentationRenderer, PrettyRenderer};

    use super::{render_model_to, render_paragraph_to};

    #[test]
    fn pretty_output_has_exactly_one_terminal_newline() -> Result<(), Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        render_paragraph_to(&mut output, "invite", true, false)?;
        assert_eq!(String::from_utf8(output.into_inner())?, "invite\n");
        Ok(())
    }

    #[test]
    fn prompt_output_is_rendered_without_a_trailing_newline() -> Result<(), Box<dyn std::error::Error>> {
        let mut output = Cursor::new(Vec::new());
        render_paragraph_to(&mut output, "Nom > ", false, false)?;
        assert_eq!(String::from_utf8(output.into_inner())?, "Nom > ");
        Ok(())
    }

    #[test]
    fn json_output_always_uses_the_structured_presentation_envelope() -> Result<(), Box<dyn std::error::Error>> {
        let mut model = PresentationModel::with_title("Cours").with_data(serde_json::json!({"id":"c1"}));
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
    fn pretty_renderer_does_not_display_machine_data() {
        let model = PresentationModel::with_title("Données").with_data(serde_json::json!({"secret":"hidden"}));
        let rendered = PrettyRenderer::new(false).render(&model).unwrap_or_default();
        assert!(!rendered.contains("hidden"));
    }
}
