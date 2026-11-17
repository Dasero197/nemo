use std::{collections::HashSet, fmt::Write as _};

use nemo_llm::{DigestImportance, DigestPurpose};

use crate::{
    ApprovedDigestDocument, DocumentItem, ElementCategory, ElementLayout, ExportError, PdfTheme,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypstTemplateModules {
    pub document_data: String,
    pub theme_data: String,
    pub nemo_kit: String,
}

/// Rend un document normalisé en source Typst, sans lancer de compileur.
pub fn render_typst_source(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
) -> Result<String, ExportError> {
    theme.validate()?;
    validate_document(document)?;

    let (mut width, mut height) = theme.page.size.dimensions();
    if matches!(theme.page.orientation, crate::PageOrientation::Landscape) {
        std::mem::swap(&mut width, &mut height);
    }

    let mut source = String::new();
    writeln!(
        source,
        "#set page(width: {width}, height: {height}, margin: (top: {}, bottom: {}, left: {}, right: {}))",
        theme.page.margin_top,
        theme.page.margin_bottom,
        theme.page.margin_left,
        theme.page.margin_right
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    writeln!(
        source,
        "#set text(font: {}, size: {}, fill: rgb({}))",
        typst_string(&theme.typography.body_font),
        theme.typography.body_size,
        typst_string(&theme.colors.text)
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    writeln!(
        source,
        "#set par(leading: {:.3}em, spacing: {})",
        theme.typography.line_spacing - 1.0,
        theme.typography.paragraph_spacing
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;

    source.push_str("\n#align(center)[\n");
    writeln!(
        source,
        "  #text({}, size: {}, weight: \"bold\", font: {}, fill: rgb({}))",
        typst_string(&document.metadata.title),
        theme.typography.heading_size,
        typst_string(&theme.typography.heading_font),
        typst_string(&theme.colors.accent)
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    source.push_str("]\n#v(1em)\n");

    let mut metadata_lines = Vec::new();
    if let Some(course) = &document.metadata.course_title {
        metadata_lines.push(format!("Cours : {course}"));
    }
    if let Some(session) = &document.metadata.session_title {
        metadata_lines.push(format!("Séance : {session}"));
    }
    if let Some(date) = &document.metadata.session_date {
        metadata_lines.push(format!("Date : {date}"));
    }
    metadata_lines.push(format!(
        "Digest : {} · révision de revue {}",
        document.metadata.digest_run_ref, document.metadata.review_revision
    ));
    for line in metadata_lines {
        writeln!(source, "#align(center)[#text({})]", typst_string(&line))
            .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    }
    source.push_str("\n#v(1em)\n");

    for section in &document.sections {
        writeln!(
            source,
            "#heading(level: 2)[#text({}, font: {}, fill: rgb({}))]",
            typst_string(&section.title),
            typst_string(&theme.typography.heading_font),
            typst_string(&theme.colors.accent)
        )
        .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;

        let element_theme = theme.elements.get(&section.category).cloned().unwrap_or_default();
        if element_theme.columns > 1 {
            writeln!(
                source,
                "#columns({}, gutter: {})[",
                element_theme.columns, element_theme.spacing
            )
            .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
        }
        for item in &section.items {
            render_item(&mut source, item, &element_theme.layout, theme)?;
            writeln!(source, "#v({})", element_theme.spacing)
                .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
        }
        if element_theme.columns > 1 {
            source.push_str("]\n");
        }
    }
    Ok(source)
}

/// Prépare les modules de données et le kit pour un template Typst personnalisé.
pub fn render_typst_template_modules(
    document: &ApprovedDigestDocument,
    theme: &PdfTheme,
) -> Result<TypstTemplateModules, ExportError> {
    theme.validate()?;
    validate_document(document)?;

    let document_data = serde_json::to_value(document)
        .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    let theme_data = serde_json::json!({
        "name": theme.theme.name,
        "version": theme.theme.version,
        "page": {
            "size": paper_size_name(theme.page.size),
            "orientation": page_orientation_name(theme.page.orientation),
            "margins": {
                "top": typst_length_value(&theme.page.margin_top),
                "bottom": typst_length_value(&theme.page.margin_bottom),
                "left": typst_length_value(&theme.page.margin_left),
                "right": typst_length_value(&theme.page.margin_right),
            },
        },
        "typography": {
            "body_font": theme.typography.body_font,
            "heading_font": theme.typography.heading_font,
            "body_size": typst_length_value(&theme.typography.body_size),
            "heading_size": typst_length_value(&theme.typography.heading_size),
            "line_spacing": theme.typography.line_spacing,
            "paragraph_spacing": typst_length_value(&theme.typography.paragraph_spacing),
        },
        "colors": {
            "text": theme.colors.text,
            "accent": theme.colors.accent,
            "border": theme.colors.border,
            "card": theme.colors.card,
        },
        "elements": theme.elements.iter().map(|(category, element)| {
            (category.as_str().to_owned(), serde_json::json!({
                "layout": element_layout_name(element.layout),
                "columns": element.columns,
                "spacing": typst_length_value(&element.spacing),
            }))
        }).collect::<serde_json::Map<_, _>>(),
    });

    Ok(TypstTemplateModules {
        document_data: data_module("doc", &document_data)?,
        theme_data: data_module("theme", &theme_data)?,
        nemo_kit: NEMO_KIT_SOURCE.to_owned(),
    })
}

/// Entrypoint that loads the versioned template contract.
#[must_use]
pub const fn typst_template_entry_point() -> &'static str {
    r#"#import "document_data.typ": doc
#import "theme_data.typ": theme
#import "nemo_kit.typ": kit
#import "template.typ": render

#render(doc, theme, kit)
"#
}

fn data_module(name: &str, value: &serde_json::Value) -> Result<String, ExportError> {
    Ok(format!("#let {name} = {}\n", typst_value(value)?))
}

fn typst_value(value: &serde_json::Value) -> Result<String, ExportError> {
    match value {
        serde_json::Value::Null => Ok("none".to_owned()),
        serde_json::Value::Bool(value) => Ok(value.to_string()),
        serde_json::Value::Number(value) => Ok(value.to_string()),
        serde_json::Value::String(value) => Ok(typst_string(value)),
        serde_json::Value::Array(values) => {
            let values = values
                .iter()
                .map(typst_value)
                .collect::<Result<Vec<_>, _>>()?;
            if values.is_empty() {
                Ok("()".to_owned())
            } else {
                Ok(format!("({},)", values.join(", ")))
            }
        }
        serde_json::Value::Object(values) => {
            if values.len() == 1
                && let Some(serde_json::Value::String(length)) = values.get("$nemo_typst_length")
            {
                return typst_length(length);
            }
            if values.is_empty() {
                return Ok("(:)".to_owned());
            }
            let fields = values
                .iter()
                .map(|(key, value)| {
                    Ok(format!(
                        "{}: {}",
                        typst_string(key),
                        typst_value(value)?
                    ))
                })
                .collect::<Result<Vec<_>, ExportError>>()?;
            Ok(format!("({})", fields.join(", ")))
        }
    }
}

fn typst_length_value(value: &str) -> serde_json::Value {
    serde_json::json!({"$nemo_typst_length": value})
}

fn typst_length(value: &str) -> Result<String, ExportError> {
    let unit_start = value
        .find(|character: char| character.is_ascii_alphabetic())
        .ok_or_else(|| ExportError::InvalidTheme("longueur Typst invalide".to_owned()))?;
    let number = value[..unit_start]
        .parse::<f64>()
        .map_err(|_| ExportError::InvalidTheme("longueur Typst invalide".to_owned()))?;
    let unit = &value[unit_start..];
    if !number.is_finite() || !matches!(unit, "pt" | "mm" | "cm" | "in") {
        return Err(ExportError::InvalidTheme(
            "longueur Typst invalide".to_owned(),
        ));
    }
    Ok(format!("{number}{unit}"))
}

const fn paper_size_name(size: crate::PaperSize) -> &'static str {
    match size {
        crate::PaperSize::A4 => "a4",
        crate::PaperSize::A5 => "a5",
        crate::PaperSize::Letter => "letter",
    }
}

const fn page_orientation_name(orientation: crate::PageOrientation) -> &'static str {
    match orientation {
        crate::PageOrientation::Portrait => "portrait",
        crate::PageOrientation::Landscape => "landscape",
    }
}

const fn element_layout_name(layout: ElementLayout) -> &'static str {
    match layout {
        ElementLayout::Auto => "auto",
        ElementLayout::Card => "card",
        ElementLayout::FormulaBlock => "formula_block",
        ElementLayout::CodeBlock => "code_block",
    }
}

const NEMO_KIT_SOURCE: &str = r##"#let title_page(metadata) = align(center)[
  #text(metadata.title, size: 20pt, weight: "bold")
  #if metadata.course_title != none {
    parbreak()
    text(metadata.course_title)
  }
  #if metadata.session_title != none {
    parbreak()
    text(metadata.session_title)
  }
]

#let table_of_contents(sections) = {
  heading(level: 2)[Sommaire]
  for section in sections {
    [#section.title #linebreak()]
  }
}

#let section_heading(title, level: 2) = heading(level: level)[#title]

#let source_reference(evidence) = {
  if evidence.len() > 0 {
    parbreak()
    text("Sources : " + evidence.map(item => {
      let resource_title = item.at("resource_title", default: none)
      if resource_title == none {
        item.resource_id
      } else {
        resource_title + " (" + item.resource_id + ")"
      }
    }).join(", "), size: 8pt)
  }
}

#let render_item(item, layout: "auto") = block(
  inset: 8pt,
  radius: 3pt,
  fill: rgb("#f5f7f9"),
  stroke: 0.5pt + rgb("#ccd4dc"),
)[
  #text(item.category, weight: "bold")
  #parbreak()
  #if layout == "code_block" {
    raw(item.content, block: true)
  } else {
    text(item.content)
  }
  #if item.latex != none {
    parbreak()
    raw(item.latex, block: true)
  }
  #if item.explanation != none {
    parbreak()
    text(item.explanation)
  }
  #source_reference(item.evidence)
]

#let definition_card(item) = render_item(item)
#let essential_note(item) = render_item(item)
#let formula_block(item) = render_item(item, layout: "formula_block")
#let example_block(item) = render_item(item)
#let exercise_block(item) = render_item(item)
#let question_block(item) = render_item(item)
#let command_block(item) = render_item(item, layout: "code_block")
#let glossary_table(items) = table(
  columns: 2,
  table.header([Notion], [Définition]),
  ..items
    .map(item => (
      item.content,
      if item.explanation == none { item.content } else { item.explanation },
    ))
    .flatten(),
)

#let kit = (
  title_page: title_page,
  table_of_contents: table_of_contents,
  section_heading: section_heading,
  render_item: render_item,
  definition_card: definition_card,
  essential_note: essential_note,
  formula_block: formula_block,
  example_block: example_block,
  exercise_block: exercise_block,
  question_block: question_block,
  command_block: command_block,
  glossary_table: glossary_table,
  source_reference: source_reference,
)
"##;

fn validate_document(document: &ApprovedDigestDocument) -> Result<(), ExportError> {
    if document.document_schema_version != 2 {
        return Err(ExportError::InvalidDocument(
            "version du modèle documentaire non prise en charge".to_owned(),
        ));
    }
    crate::validate_metadata(&document.metadata)?;
    if document.sections.is_empty() || document.selected_categories.is_empty() {
        return Err(ExportError::InvalidDocument(
            "le document ne contient aucune section sélectionnée".to_owned(),
        ));
    }

    let mut selected = HashSet::with_capacity(document.selected_categories.len());
    if document
        .selected_categories
        .iter()
        .any(|category| !selected.insert(*category))
    {
        return Err(ExportError::InvalidDocument(
            "la sélection contient une catégorie dupliquée".to_owned(),
        ));
    }
    let mut rendered_categories = HashSet::with_capacity(document.sections.len());
    let mut item_ids = HashSet::new();
    let mut item_count = 0_usize;
    for section in &document.sections {
        if !selected.contains(&section.category)
            || !rendered_categories.insert(section.category)
            || section.items.is_empty()
        {
            return Err(ExportError::InvalidDocument(
                "les sections ne correspondent pas aux catégories sélectionnées".to_owned(),
            ));
        }
        for item in &section.items {
            item_count = item_count.saturating_add(1);
            if item_count > 500 {
                return Err(ExportError::TooManyItems);
            }
            if item.category != section.category
                || item.id.trim().is_empty()
                || item.id.chars().count() > 128
                || !item_ids.insert(item.id.as_str())
                || item.content.trim().is_empty()
                || item.canonical_content.trim().is_empty()
                || item.evidence.is_empty()
            {
                return Err(ExportError::InvalidDocument(
                    "un élément est vide, dupliqué ou incohérent avec sa section".to_owned(),
                ));
            }
        }
    }
    if rendered_categories.len() != selected.len() {
        return Err(ExportError::InvalidDocument(
            "une catégorie sélectionnée ne possède aucun élément".to_owned(),
        ));
    }
    Ok(())
}

fn render_item(
    source: &mut String,
    item: &DocumentItem,
    configured_layout: &ElementLayout,
    theme: &PdfTheme,
) -> Result<(), ExportError> {
    let layout = match configured_layout {
        ElementLayout::Auto => match item.category {
            ElementCategory::Formula => ElementLayout::FormulaBlock,
            ElementCategory::KeyCommand => ElementLayout::CodeBlock,
            _ => ElementLayout::Card,
        },
        layout => *layout,
    };
    writeln!(
        source,
        "#block(inset: 8pt, radius: 3pt, fill: rgb({}), stroke: 0.5pt + rgb({}))[",
        typst_string(&theme.colors.card),
        typst_string(&theme.colors.border)
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    writeln!(
        source,
        "  #text({}, weight: \"bold\", fill: rgb({}))",
        typst_string(item.category.label()),
        typst_string(&theme.colors.accent)
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    source.push_str("  #parbreak()\n");

    let labels = item_labels(item);
    if !labels.is_empty() {
        writeln!(source, "  #text({})", typst_string(&labels))
            .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
        source.push_str("  #parbreak()\n");
    }

    if matches!(layout, ElementLayout::CodeBlock) {
        writeln!(source, "  #raw({}, block: true)", typst_string(&item.content))
    } else {
        writeln!(source, "  #text({})", typst_string(&item.content))
    }
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;

    if let Some(latex) = &item.latex {
        source.push_str("  #parbreak()\n");
        writeln!(source, "  #raw({}, block: true)", typst_string(latex))
            .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    }

    if let Some(explanation) = &item.explanation {
        source.push_str("  #parbreak()\n");
        writeln!(source, "  #text({})", typst_string(explanation))
            .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    }

    let evidence = item
        .evidence
        .iter()
        .map(|entry| {
            let source = entry.resource_title.as_ref().map_or_else(
                || entry.resource_id.clone(),
                |title| format!("{title} ({})", entry.resource_id),
            );
            let mut details = vec![source];
            if let Some(page) = entry.page_number {
                details.push(format!("p. {page}"));
            }
            if let (Some(start), Some(end)) = (entry.start_ms, entry.end_ms) {
                details.push(format!("{}–{}", format_time(start), format_time(end)));
            }
            if let Some(excerpt) = &entry.quote_or_excerpt {
                details.push(format!("«{excerpt}»"));
            }
            details.join(" · ")
        })
        .collect::<Vec<_>>()
        .join(" ; ");
    source.push_str("  #parbreak()\n");
    writeln!(
        source,
        "  #text({}, size: 8pt, fill: rgb({}))",
        typst_string(&format!("Sources : {evidence}")),
        typst_string(&theme.colors.text)
    )
    .map_err(|error| ExportError::InvalidDocument(error.to_string()))?;
    source.push_str("]\n");
    Ok(())
}

fn item_labels(item: &DocumentItem) -> String {
    let mut labels = Vec::new();
    if let Some(importance) = item.importance {
        labels.push(format!("Importance : {}", importance_label(importance)));
    }
    if !item.purposes.is_empty() {
        labels.push(format!(
            "Finalités : {}",
            item.purposes.iter().copied().map(purpose_label).collect::<Vec<_>>().join(", ")
        ));
    }
    if !item.topic_ids.is_empty() {
        labels.push(format!("Notions : {}", item.topic_ids.join(", ")));
    }
    labels.join(" · ")
}

const fn importance_label(importance: DigestImportance) -> &'static str {
    match importance {
        DigestImportance::Essential => "essentielle",
        DigestImportance::Important => "importante",
        DigestImportance::Supplementary => "complémentaire",
    }
}

const fn purpose_label(purpose: DigestPurpose) -> &'static str {
    match purpose {
        DigestPurpose::Memorize => "mémoriser",
        DigestPurpose::Understand => "comprendre",
        DigestPurpose::Apply => "appliquer",
        DigestPurpose::Revise => "réviser",
        DigestPurpose::PrepareExam => "préparer une évaluation",
    }
}

fn format_time(milliseconds: u64) -> String {
    let minutes = milliseconds / 60_000;
    let seconds = (milliseconds / 1_000) % 60;
    let remainder = milliseconds % 1_000;
    format!("{minutes:02}:{seconds:02}.{remainder:03}")
}

fn typst_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character.is_control() => {
                let _ = write!(escaped, "\\u{{{:x}}}", u32::from(character));
            }
            character => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::{
        DetailLevel, DocumentMetadata, ElementCategory, PdfProfile, ReviewState,
        ReviewedDigestItem, SelectionOptions,
    };
    use nemo_llm::{
        DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestPurpose,
        DigestReviewState,
    };

    fn document(content: &str) -> ApprovedDigestDocument {
        let item = DigestItem {
            id: "definition-1".to_owned(),
            kind: DigestItemKind::Definition,
            content: content.to_owned(),
            review_state: DigestReviewState::NeedsReview,
            topic_ids: vec!["topic-1".to_owned()],
            evidence: vec![DigestEvidence {
                resource_id: "resource-1".to_owned(),
                session_id: Some("session-1".to_owned()),
                page_number: Some(3),
                start_ms: Some(1_250),
                end_ms: Some(3_500),
                quote_or_excerpt: Some("extrait source".to_owned()),
            }],
            latex: None,
            explanation: Some("Explication vérifiée.".to_owned()),
            purposes: vec![DigestPurpose::Understand],
            importance: Some(DigestImportance::Essential),
            presentation: None,
        };
        ApprovedDigestDocument::build(
            DocumentMetadata {
                title: "Support".to_owned(),
                course_title: Some("Mathématiques".to_owned()),
                session_title: Some("Séance 1".to_owned()),
                session_date: Some("2026-11-17".to_owned()),
                digest_run_ref: "run-123".to_owned(),
                digest_schema_version: 2,
                review_revision: 4,
            },
            &[ReviewedDigestItem {
                item,
                review_state: ReviewState::Approved,
            }],
            &SelectionOptions {
                profile: PdfProfile::Understanding,
                include: Some(vec![ElementCategory::Definition]),
                exclude: None,
                detail_level: DetailLevel::Standard,
            },
        )
        .expect("document normalisé")
    }

    #[test]
    fn typst_renderer_keeps_text_data_and_provenance_literal() {
        let hostile_content = "#include \"/etc/passwd\"\n#let injected = true";
        let source = render_typst_source(&document(hostile_content), &PdfTheme::default())
            .expect("source Typst");
        assert!(source.contains(r##"#text("#include \"/etc/passwd\"\n#let injected = true")"##));
        assert!(source.contains("Sources : resource-1 · p. 3 · 00:01.250–00:03.500 · «extrait source»"));
        assert!(!source.contains("\n#include \"/etc/passwd\""));
        assert!(source.contains("révision de revue 4"));
    }

    #[test]
    fn typst_renderer_uses_enriched_source_titles_without_dropping_ids() {
        let mut document = document("Définition");
        document.sections[0].items[0].evidence[0].resource_title =
            Some("Cours de mathématiques.pdf".to_owned());

        let source =
            render_typst_source(&document, &PdfTheme::default()).expect("source Typst");
        assert!(source.contains("Sources : Cours de mathématiques.pdf (resource-1)"));

        let modules = render_typst_template_modules(&document, &PdfTheme::default())
            .expect("modules du template");
        assert!(modules.document_data.contains("Cours de mathématiques.pdf"));
        assert!(modules.document_data.contains("resource-1"));
    }

    #[test]
    fn typst_renderer_uses_theme_page_and_category_layout() {
        let mut theme = PdfTheme::default();
        theme.page.orientation = crate::PageOrientation::Landscape;
        theme.elements.insert(
            ElementCategory::Definition,
            crate::ElementTheme {
                layout: ElementLayout::CodeBlock,
                columns: 2,
                spacing: "10pt".to_owned(),
            },
        );
        let source = render_typst_source(&document("Contenu fidèle."), &theme)
            .expect("source Typst");
        assert!(source.contains("#set page(width: 297mm, height: 210mm"));
        assert!(source.contains("#columns(2, gutter: 10pt)"));
        assert!(source.contains("#raw(\"Contenu fidèle.\", block: true)"));
    }

    #[test]
    fn typst_renderer_keeps_latex_even_with_a_card_theme_layout() {
        let mut document = document("Formule canonique.");
        document.selected_categories[0] = ElementCategory::Formula;
        document.sections[0].category = ElementCategory::Formula;
        document.sections[0].title = ElementCategory::Formula.label().to_owned();
        document.sections[0].items[0].category = ElementCategory::Formula;
        document.sections[0].items[0].latex = Some(r"\int_a^b f(x)\,dx".to_owned());
        let mut theme = PdfTheme::default();
        theme.elements.insert(
            ElementCategory::Formula,
            crate::ElementTheme {
                layout: ElementLayout::Card,
                ..crate::ElementTheme::default()
            },
        );
        let source = render_typst_source(&document, &theme).expect("source Typst");
        assert!(source.contains(r#"#raw("\\int_a^b f(x)\\,dx", block: true)"#));
    }

    #[test]
    fn template_modules_expose_only_normalized_data_and_the_stable_kit_contract() {
        let document = document("Définition littérale : #let injected = true");
        let modules =
            render_typst_template_modules(&document, &PdfTheme::default()).expect("modules");
        assert!(modules.document_data.contains("#let doc ="));
        assert!(modules.document_data.contains("canonical_content"));
        assert!(modules.document_data.contains("resource_id"));
        assert!(modules
            .document_data
            .contains(r#""Définition littérale : #let injected = true""#));
        assert!(modules.theme_data.contains("#let theme ="));
        assert!(modules.theme_data.contains(r#""margins":"#));
        assert!(modules.theme_data.contains(r#""elements": (:)"#));
        assert!(modules.nemo_kit.contains("#let render_item(item"));
        assert!(typst_template_entry_point().contains("#render(doc, theme, kit)"));
    }

    #[test]
    fn typst_renderer_rejects_documents_with_inconsistent_categories() {
        let mut document = document("Contenu fidèle.");
        document.sections[0].items[0].category = ElementCategory::Formula;
        assert_eq!(
            render_typst_source(&document, &PdfTheme::default()),
            Err(ExportError::InvalidDocument(
                "un élément est vide, dupliqué ou incohérent avec sa section".to_owned()
            ))
        );
    }
}
