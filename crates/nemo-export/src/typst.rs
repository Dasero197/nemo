use std::{collections::HashSet, fmt::Write as _};

use nemo_domain::digest::{DigestImportance, DigestOriginType, DigestPurpose};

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

    let heading_size = typst_length(&theme.typography.heading_size)?;
    let mut source = String::new();
    source.push_str("#set page(\n");
    writeln!(source, "  width: {width}, height: {height},").map_err(render_error)?;
    writeln!(
        source,
        "  margin: (top: {}, bottom: {}, left: {}, right: {}),",
        theme.page.margin_top,
        theme.page.margin_bottom,
        theme.page.margin_left,
        theme.page.margin_right
    )
    .map_err(render_error)?;
    source.push_str("  header: context [\n");
    writeln!(
        source,
        "    #grid(columns: (1fr, auto), gutter: 8pt, [#text(\"NEMO\", size: 8pt, weight: \"bold\", fill: rgb({}))], [#text(\"SUPPORT PÉDAGOGIQUE\", size: 6.8pt, weight: \"medium\", fill: rgb(\"#71808C\"))])",
        typst_string(&theme.colors.accent)
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "    #line(length: 100%, stroke: 0.5pt + rgb({}))",
        typst_string(&theme.colors.border)
    )
    .map_err(render_error)?;
    source.push_str("  ],\n  footer: context [\n");
    writeln!(
        source,
        "    #line(length: 100%, stroke: 0.5pt + rgb({}))",
        typst_string(&theme.colors.border)
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "    #grid(columns: (1fr, auto), gutter: 8pt, [#text({}, size: 6.8pt, weight: \"bold\", fill: rgb({}))], [#text(\"PAGE\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\")) #h(3pt) #counter(page).display()])",
        typst_string(&format!("GÉNÉRÉ AVEC NEMO · THÈME {}", theme.theme.name.to_uppercase())),
        typst_string(&theme.colors.accent)
    )
    .map_err(render_error)?;
    source.push_str("  ],\n)\n");

    writeln!(
        source,
        "#set text(font: ({}, \"Libertinus Serif\"), size: {}, fill: rgb({}))",
        typst_string(&theme.typography.body_font),
        theme.typography.body_size,
        typst_string(&theme.colors.text)
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "#set heading(numbering: none)\n#show heading: set text(font: ({}, {}, \"Libertinus Serif\"), weight: \"bold\")",
        typst_string(&theme.typography.heading_font),
        typst_string(&theme.typography.body_font)
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "#set par(leading: {:.3}em, spacing: {}, first-line-indent: 0pt, justify: false)",
        theme.typography.line_spacing - 1.0,
        theme.typography.paragraph_spacing
    )
    .map_err(render_error)?;

    source.push_str("\n#v(8pt)\n");
    writeln!(
        source,
        "#block(breakable: false, fill: rgb(\"#EAF3F2\"), stroke: (left: 3pt + rgb({})), inset: (x: 16pt, y: 14pt), radius: 6pt)[",
        typst_string(&theme.colors.accent)
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "  #text(\"SUPPORT DE COURS\", size: 7.5pt, weight: \"bold\", fill: rgb({}))",
        typst_string(&theme.colors.accent)
    )
    .map_err(render_error)?;
    source.push_str("  #v(6pt)\n");
    writeln!(
        source,
        "  #text({}, size: {} * 1.28, weight: \"bold\", font: ({}, {}, \"Libertinus Serif\"), fill: rgb(\"#24313D\"))",
        typst_string(&document.metadata.title),
        heading_size,
        typst_string(&theme.typography.heading_font),
        typst_string(&theme.typography.body_font)
    )
    .map_err(render_error)?;
    source.push_str("  #v(11pt)\n");
    source.push_str("  #grid(columns: (1fr, 1fr), gutter: 12pt,\n");
    writeln!(
        source,
        "    [#text(\"COURS\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\")) #v(2pt) #text({}, size: 9pt, weight: \"medium\")],",
        typst_string(document.metadata.course_title.as_deref().unwrap_or("—"))
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "    [#text(\"SÉANCE\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\")) #v(2pt) #text({}, size: 9pt, weight: \"medium\")],",
        typst_string(document.metadata.session_title.as_deref().unwrap_or("—"))
    )
    .map_err(render_error)?;
    source.push_str("  )\n  #v(8pt)\n  #grid(columns: (1fr, 1fr), gutter: 12pt,\n");
    writeln!(
        source,
        "    [#text(\"DATE\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\")) #v(2pt) #text({}, size: 8pt)],",
        typst_string(document.metadata.session_date.as_deref().unwrap_or("—"))
    )
    .map_err(render_error)?;
    writeln!(
        source,
        "    [#text(\"RÉVISION APPROUVÉE\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\")) #v(2pt) #text({}, size: 8pt)],",
        typst_string(&format!("Révision {}", document.metadata.review_revision))
    )
    .map_err(render_error)?;
    source.push_str("  )\n  #v(7pt)\n");
    writeln!(
        source,
        "  #text({}, size: 6.5pt, fill: rgb(\"#71808C\"))",
        typst_string(&format!("Digest · {}", document.metadata.digest_run_ref))
    )
    .map_err(render_error)?;
    source.push_str("]\n#v(8pt)\n");

    for section in &document.sections {
        source.push_str("#v(8pt)\n");
        writeln!(
            source,
            "#block(inset: (left: 8pt, y: 2pt), stroke: (left: 2.2pt + rgb({})))[",
            typst_string(&theme.colors.accent)
        )
        .map_err(render_error)?;
        writeln!(
            source,
            "  #text({}, size: {} * 0.85, weight: \"bold\", font: ({}, {}, \"Libertinus Serif\"), fill: rgb({}))",
            typst_string(&section.title),
            heading_size,
            typst_string(&theme.typography.heading_font),
            typst_string(&theme.typography.body_font),
            typst_string(&theme.colors.text)
        )
        .map_err(render_error)?;
        writeln!(
            source,
            "  #text({}, size: 6.5pt, fill: rgb(\"#71808C\"))",
            typst_string(&format!(
                "{} élément{}",
                section.items.len(),
                if section.items.len() > 1 { "s" } else { "" }
            ))
        )
        .map_err(render_error)?;
        source.push_str("]\n#v(4pt)\n");

        let element_theme = theme.elements.get(&section.category).cloned().unwrap_or_default();
        if element_theme.columns > 1 {
            writeln!(
                source,
                "#columns({}, gutter: {})[",
                element_theme.columns, element_theme.spacing
            )
            .map_err(render_error)?;
        }
        for item in &section.items {
            render_item(&mut source, item, &element_theme.layout, theme)?;
            writeln!(source, "#v({})", element_theme.spacing).map_err(render_error)?;
        }
        if element_theme.columns > 1 {
            source.push_str("]\n");
        }
    }
    Ok(source)
}

fn render_error(error: std::fmt::Error) -> ExportError {
    ExportError::InvalidDocument(error.to_string())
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
            let values = values.iter().map(typst_value).collect::<Result<Vec<_>, _>>()?;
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
                .map(|(key, value)| Ok(format!("{}: {}", typst_string(key), typst_value(value)?)))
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
        return Err(ExportError::InvalidTheme("longueur Typst invalide".to_owned()));
    }
    Ok(format!("{number}{unit}"))
}

const fn paper_size_name(size: crate::PaperSize) -> &'static str {
    match size {
        crate::PaperSize::A4 => "a4",
        crate::PaperSize::A5 => "a5",
        // Nom Typst du format US Letter.
        crate::PaperSize::Letter => "us-letter",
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

const NEMO_KIT_SOURCE: &str = include_str!("../../../templates/nemo-kit.typ");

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
    if document.selected_categories.iter().any(|category| !selected.insert(*category)) {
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
                || (item.evidence.is_empty() && item.origin_type != DigestOriginType::AiEnriched)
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
    let (fill, edge) = if item.origin_type == DigestOriginType::AiEnriched {
        ("#F5F3FF", "#5B4BC4")
    } else if matches!(item.category, ElementCategory::Uncertainty) {
        ("#FFF7E8", "#B7791F")
    } else {
        ("#FFFFFF", theme.colors.accent.as_str())
    };
    writeln!(
        source,
        "#block(breakable: false, inset: (x: 11pt, y: 9pt), radius: 5pt, fill: rgb({}), stroke: (left: 2pt + rgb({})))[",
        typst_string(fill),
        typst_string(edge)
    )
    .map_err(render_error)?;

    write_item_badges(source, item)?;

    match layout {
        ElementLayout::CodeBlock => {
            source.push_str("  #block(fill: rgb(\"#F1F4F6\"), inset: 8pt, radius: 4pt)[\n");
            writeln!(source, "    #raw({}, block: true)", typst_string(&item.content))
                .map_err(render_error)?;
            source.push_str("  ]\n");
        }
        ElementLayout::FormulaBlock => {
            source.push_str("  #block(fill: rgb(\"#EAF3F2\"), inset: 9pt, radius: 4pt)[\n");
            source.push_str(
                "    #text(\"FORMULE\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#176B68\"))\n",
            );
            write_labeled_content(source, &item.content, item.category, &theme.colors.accent)?;
            source.push_str("  ]\n");
        }
        ElementLayout::Auto | ElementLayout::Card => {
            write_labeled_content(source, &item.content, item.category, &theme.colors.accent)?;
        }
    }

    if let Some(latex) = &item.latex {
        source.push_str("  #v(6pt)\n  #block(fill: rgb(\"#EAF3F2\"), inset: 8pt, radius: 4pt)[\n");
        source.push_str(
            "    #text(\"EXPRESSION\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#176B68\"))\n",
        );
        writeln!(source, "    #raw({}, block: true)", typst_string(latex)).map_err(render_error)?;
        source.push_str("  ]\n");
    }

    if let Some(explanation) = &item.explanation
        && !item.content.contains(explanation)
    {
        source.push_str("  #v(6pt)\n  #block(fill: rgb(\"#F5F8F9\"), inset: 7pt, radius: 4pt)[\n");
        source.push_str(
            "    #text(\"EXPLICATION\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\"))\n",
        );
        writeln!(source, "    #text({}, size: 9pt)", typst_string(explanation))
            .map_err(render_error)?;
        source.push_str("  ]\n");
    }

    if item.origin_type == DigestOriginType::AiEnriched {
        source.push_str(
            "  #v(6pt)\n  #block(breakable: false, fill: rgb(\"#EFEAFE\"), inset: (x: 8pt, y: 5pt), radius: 4pt, stroke: 0.35pt + rgb(\"#C8BDF5\"))[\n",
        );
        source.push_str(
            "    #text(\"Complément généré par Nemo — non présent dans les sources fournies\", size: 7pt, weight: \"bold\", fill: rgb(\"#4B3CA8\"))\n",
        );
        if !item.derived_from_item_ids.is_empty() {
            writeln!(
                source,
                "    #linebreak() #text({}, size: 6.5pt, fill: rgb(\"#5B4BC4\"))",
                typst_string(&format!("Rattaché à : {}", item.derived_from_item_ids.join(", ")))
            )
            .map_err(render_error)?;
        }
        source.push_str("  ]\n");
    }

    write_source_references(source, &item.evidence)?;
    source.push_str("]\n");
    Ok(())
}

fn write_item_badges(source: &mut String, item: &DocumentItem) -> Result<(), ExportError> {
    let mut badges = Vec::new();
    match item.origin_type {
        DigestOriginType::AiEnriched => {
            badges.push(("COMPLÉMENT IA · HORS SOURCES".to_owned(), "enriched"));
        }
        DigestOriginType::SourceSynthesized => {
            badges.push(("SYNTHÈSE SOURCES".to_owned(), "neutral"));
        }
        DigestOriginType::SourceExtracted | DigestOriginType::LegacyUnknown => {}
    }
    if let Some(subtype) = item.subtype.as_deref() {
        badges.push((subtype.to_uppercase(), "neutral"));
    }
    if let Some(importance) = item.importance {
        let label = match importance {
            DigestImportance::Essential => "ESSENTIEL",
            DigestImportance::Important => "IMPORTANT",
            DigestImportance::Supplementary => "COMPLÉMENTAIRE",
        };
        badges.push((label.to_owned(), "accent"));
    }
    for purpose in &item.purposes {
        badges.push((purpose_badge_label(*purpose).to_owned(), "neutral"));
    }
    for topic in &item.topic_ids {
        badges.push((format!("NOTION · {topic}"), "neutral"));
    }
    if badges.is_empty() {
        return Ok(());
    }

    for (index, (label, tone)) in badges.iter().enumerate() {
        if index > 0 {
            source.push_str("  #h(4pt)\n");
        }
        let (fill, text) = match *tone {
            "accent" => ("#EAF3F2", "#176B68"),
            "enriched" => ("#EFEAFE", "#4B3CA8"),
            _ => ("#F5F8F9", "#71808C"),
        };
        writeln!(
            source,
            "  #box(fill: rgb({}), stroke: 0.35pt + rgb(\"#DCE5E8\"), inset: (x: 6pt, y: 2.5pt), radius: 3pt)[#text({}, size: 6.8pt, weight: \"bold\", fill: rgb({}))]",
            typst_string(fill),
            typst_string(label),
            typst_string(text)
        )
        .map_err(render_error)?;
    }
    source.push_str("  #v(6pt)\n");
    Ok(())
}

fn write_labeled_content(
    source: &mut String,
    value: &str,
    category: ElementCategory,
    accent: &str,
) -> Result<(), ExportError> {
    if let Some((label, remainder)) = value.split_once(": ") {
        if is_category_content_prefix(category, label.trim()) {
            writeln!(source, "  #text({})", typst_string(remainder)).map_err(render_error)?;
        } else {
            writeln!(
                source,
                "  #text({}, weight: \"bold\", fill: rgb({}))#text(\": \")#text({})",
                typst_string(label.trim()),
                typst_string(accent),
                typst_string(remainder)
            )
            .map_err(render_error)?;
        }
    } else {
        writeln!(source, "  #text({})", typst_string(value)).map_err(render_error)?;
    }
    Ok(())
}

fn is_category_content_prefix(category: ElementCategory, label: &str) -> bool {
    match category {
        ElementCategory::CourseOutline => label.eq_ignore_ascii_case("Plan du cours"),
        ElementCategory::Section => {
            label.eq_ignore_ascii_case("Section") || label.eq_ignore_ascii_case("Sections")
        }
        ElementCategory::Summary => {
            label.eq_ignore_ascii_case("Résumé") || label.eq_ignore_ascii_case("Résumés")
        }
        ElementCategory::Definition => {
            label.eq_ignore_ascii_case("Définition") || label.eq_ignore_ascii_case("Définitions")
        }
        ElementCategory::Formula => {
            label.eq_ignore_ascii_case("Formule") || label.eq_ignore_ascii_case("Formules")
        }
        ElementCategory::Example => {
            label.eq_ignore_ascii_case("Exemple") || label.eq_ignore_ascii_case("Exemples")
        }
        ElementCategory::Exercise => {
            label.eq_ignore_ascii_case("Exercice") || label.eq_ignore_ascii_case("Exercices")
        }
        ElementCategory::ProfessorEmphasis => {
            label.eq_ignore_ascii_case("Point souligné par le professeur")
                || label.eq_ignore_ascii_case("Points soulignés par le professeur")
                || label.eq_ignore_ascii_case("À retenir du cours")
        }
        ElementCategory::Uncertainty => {
            label.eq_ignore_ascii_case("Point à clarifier")
                || label.eq_ignore_ascii_case("Points à clarifier")
                || label.eq_ignore_ascii_case("À clarifier")
        }
        ElementCategory::GlossaryEntry => {
            label.eq_ignore_ascii_case("Glossaire")
                || label.eq_ignore_ascii_case("Entrée de glossaire")
        }
        ElementCategory::FlashcardDraft => {
            label.eq_ignore_ascii_case("Carte mémoire")
                || label.eq_ignore_ascii_case("Cartes mémoire proposées")
        }
        ElementCategory::QuestionDraft => {
            label.eq_ignore_ascii_case("Question proposée")
                || label.eq_ignore_ascii_case("Questions proposées")
        }
        ElementCategory::EssentialPoint => {
            label.eq_ignore_ascii_case("Point essentiel")
                || label.eq_ignore_ascii_case("Points essentiels")
        }
        ElementCategory::ComprehensionQuestion => {
            label.eq_ignore_ascii_case("Question de compréhension")
                || label.eq_ignore_ascii_case("Questions de compréhension")
                || label.eq_ignore_ascii_case("Compréhension")
        }
        ElementCategory::Application => {
            label.eq_ignore_ascii_case("Application")
                || label.eq_ignore_ascii_case("Applications pratiques")
        }
        ElementCategory::KeyCommand => {
            label.eq_ignore_ascii_case("Commande")
                || label.eq_ignore_ascii_case("Commande / syntaxe")
        }
        ElementCategory::Comparison => {
            label.eq_ignore_ascii_case("Comparaison") || label.eq_ignore_ascii_case("Comparaisons")
        }
        ElementCategory::ExamGuidance => {
            label.eq_ignore_ascii_case("Conseil d'examen")
                || label.eq_ignore_ascii_case("Conseils d'examen")
        }
        ElementCategory::RevisionChecklist => {
            label.eq_ignore_ascii_case("Liste de révision")
                || label.eq_ignore_ascii_case("Listes de révision")
                || label.eq_ignore_ascii_case("Checklist de révision")
        }
        ElementCategory::Principle => {
            label.eq_ignore_ascii_case("Principe")
                || label.eq_ignore_ascii_case("Principes fondamentaux")
        }
        ElementCategory::Prerequisite => label.eq_ignore_ascii_case("Prérequis"),
        ElementCategory::TheoremOrLaw => {
            label.eq_ignore_ascii_case("Théorème")
                || label.eq_ignore_ascii_case("Loi")
                || label.eq_ignore_ascii_case("Théorèmes et lois")
        }
        ElementCategory::Assumption => {
            label.eq_ignore_ascii_case("Hypothèse") || label.eq_ignore_ascii_case("Hypothèses")
        }
        ElementCategory::ProofOutline => {
            label.eq_ignore_ascii_case("Démonstration")
                || label.eq_ignore_ascii_case("Ébauche de démonstration")
        }
        ElementCategory::Algorithm => {
            label.eq_ignore_ascii_case("Algorithme") || label.eq_ignore_ascii_case("Algorithmes")
        }
        ElementCategory::Procedure => {
            label.eq_ignore_ascii_case("Procédure") || label.eq_ignore_ascii_case("Procédures")
        }
        ElementCategory::WorkflowStep => {
            label.eq_ignore_ascii_case("Étape") || label.eq_ignore_ascii_case("Étapes de workflow")
        }
        ElementCategory::CaseStudy => {
            label.eq_ignore_ascii_case("Étude de cas")
                || label.eq_ignore_ascii_case("Études de cas")
        }
        ElementCategory::Counterexample => {
            label.eq_ignore_ascii_case("Contre-exemple")
                || label.eq_ignore_ascii_case("Contre-exemples")
        }
        ElementCategory::Analogy => {
            label.eq_ignore_ascii_case("Analogie") || label.eq_ignore_ascii_case("Analogies")
        }
        ElementCategory::Limitation => {
            label.eq_ignore_ascii_case("Limite") || label.eq_ignore_ascii_case("Limites")
        }
        ElementCategory::TradeOff => label.eq_ignore_ascii_case("Compromis"),
        ElementCategory::CommonPitfall => {
            label.eq_ignore_ascii_case("Piège courant")
                || label.eq_ignore_ascii_case("Pièges courants")
        }
    }
}

fn write_source_references(
    source: &mut String,
    evidence: &[crate::DocumentEvidence],
) -> Result<(), ExportError> {
    if evidence.is_empty() {
        return Ok(());
    }
    source.push_str(
        "  #v(7pt)\n  #block(breakable: false, fill: rgb(\"#F5F8F9\"), inset: (x: 8pt, y: 6pt), radius: 4pt, stroke: 0.35pt + rgb(\"#DCE5E8\"))[\n",
    );
    source.push_str(
        "    #text(\"RÉFÉRENCES\", size: 6.5pt, weight: \"bold\", fill: rgb(\"#71808C\"))\n    #v(4pt)\n",
    );
    for (index, entry) in evidence.iter().enumerate() {
        let label = entry.resource_title.as_deref().unwrap_or(&entry.resource_id);
        let mut locations = Vec::new();
        if let Some(page) = entry.page_number {
            locations.push(format!("p. {page}"));
        }
        if let (Some(start), Some(end)) = (entry.start_ms, entry.end_ms) {
            locations.push(format!("{}–{}", format_time(start), format_time(end)));
        }
        source.push_str("    #grid(columns: (1fr, auto), gutter: 6pt,\n");
        writeln!(
            source,
            "      [#text({}, size: 7.5pt, weight: \"medium\", fill: rgb(\"#24313D\")) #linebreak() #text({}, size: 6.2pt, fill: rgb(\"#71808C\"))],",
            typst_string(label),
            typst_string(&entry.resource_id)
        )
        .map_err(render_error)?;
        if locations.is_empty() {
            source.push_str("      [],\n");
        } else {
            writeln!(
                source,
                "      [#box(fill: rgb(\"#EAF3F2\"), inset: (x: 5pt, y: 2pt), radius: 3pt)[#text({}, size: 6.8pt, weight: \"bold\", fill: rgb(\"#176B68\"))]],",
                typst_string(&locations.join(" · "))
            )
            .map_err(render_error)?;
        }
        source.push_str("    )\n");
        if let Some(excerpt) = &entry.quote_or_excerpt {
            source.push_str(
                "    #v(2pt)\n    #block(inset: (left: 6pt, right: 3pt), stroke: (left: 1pt + rgb(\"#DCE5E8\")))[\n",
            );
            writeln!(
                source,
                "      #text({}, size: 7pt, style: \"italic\", fill: rgb(\"#71808C\"))",
                typst_string(excerpt)
            )
            .map_err(render_error)?;
            source.push_str("    ]\n");
        }
        if index + 1 < evidence.len() {
            source.push_str(
                "    #v(4pt)\n    #line(length: 100%, stroke: 0.3pt + rgb(\"#DCE5E8\"))\n    #v(4pt)\n",
            );
        }
    }
    source.push_str("  ]\n");
    Ok(())
}

fn purpose_badge_label(purpose: DigestPurpose) -> &'static str {
    match purpose {
        DigestPurpose::Memorize => "À MÉMORISER",
        DigestPurpose::Understand => "À COMPRENDRE",
        DigestPurpose::Apply => "À APPLIQUER",
        DigestPurpose::Revise => "À RÉVISER",
        DigestPurpose::PrepareExam => "PRÉPARATION ÉVALUATION",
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
    use nemo_domain::digest::{
        DigestEvidence, DigestImportance, DigestItem, DigestItemKind, DigestItemOrigin,
        DigestOriginType, DigestPurpose, DigestReviewState,
    };

    fn document(content: &str) -> ApprovedDigestDocument {
        let item = DigestItem {
            id: "definition-1".to_owned(),
            kind: DigestItemKind::Definition,
            subtype: None,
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
            origin: Some(DigestItemOrigin {
                origin_type: DigestOriginType::SourceExtracted,
                derived_from_item_ids: Vec::new(),
                instruction_ref: None,
            }),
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
            &[ReviewedDigestItem { item, review_state: ReviewState::Approved }],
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
        assert!(source.contains("#text(\"RÉFÉRENCES\""));
        assert!(source.contains("#text(\"resource-1\""));
        assert!(source.contains("p. 3 · 00:01.250–00:03.500"));
        assert!(!source.contains("Sources : resource-1"));
        assert!(!source.contains("\n#include \"/etc/passwd\""));
        assert!(source.contains("Révision 4"));
    }

    #[test]
    fn typst_renderer_uses_enriched_source_titles_without_dropping_ids() {
        let mut document = document("Définition");
        document.sections[0].items[0].evidence[0].resource_title =
            Some("Cours de mathématiques.pdf".to_owned());

        let source = render_typst_source(&document, &PdfTheme::default()).expect("source Typst");
        assert!(source.contains("#text(\"Cours de mathématiques.pdf\""));
        assert!(source.contains("#text(\"resource-1\""));

        let modules = render_typst_template_modules(&document, &PdfTheme::default())
            .expect("modules du template");
        assert!(modules.document_data.contains("Cours de mathématiques.pdf"));
        assert!(modules.document_data.contains("resource-1"));
    }

    #[test]
    fn typst_renderer_marks_enrichment_without_fabricating_source_evidence() {
        let mut document = document("Analogie complémentaire.");
        let item = &mut document.sections[0].items[0];
        item.origin_type = DigestOriginType::AiEnriched;
        item.derived_from_item_ids = vec!["source-item-1".to_owned()];
        item.evidence.clear();

        let source = render_typst_source(&document, &PdfTheme::default()).expect("source Typst");
        assert!(source.contains("COMPLÉMENT IA · HORS SOURCES"));
        assert!(
            source.contains("Complément généré par Nemo — non présent dans les sources fournies")
        );
        assert!(source.contains("Rattaché à : source-item-1"));
        assert!(!source.contains("#text(\"RÉFÉRENCES\""));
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
        let source =
            render_typst_source(&document("Contenu fidèle."), &theme).expect("source Typst");
        assert!(source.contains("width: 297mm, height: 210mm"));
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
            crate::ElementTheme { layout: ElementLayout::Card, ..crate::ElementTheme::default() },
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
        assert!(modules.document_data.contains(r#""Définition littérale : #let injected = true""#));
        assert!(modules.theme_data.contains("#let theme ="));
        assert!(modules.theme_data.contains(r#""margins":"#));
        assert!(modules.theme_data.contains(r#""elements": (:)"#));
        assert!(modules.nemo_kit.contains("#let render_item(item"));
        assert!(modules.nemo_kit.contains("#let category_label(category)"));
        assert!(modules.nemo_kit.contains("RÉFÉRENCES"));
        assert!(modules.nemo_kit.contains("#let lead_content(value, category)"));
        assert!(typst_template_entry_point().contains("#render(doc, theme, kit)"));
    }

    #[test]
    fn typst_renderer_has_modern_branding_pagination_and_structured_metadata() {
        let source = render_typst_source(
            &document("Concept : une notion clairement présentée."),
            &PdfTheme::default(),
        )
        .expect("source Typst");
        assert!(source.contains("NEMO"));
        assert!(source.contains("GÉNÉRÉ AVEC NEMO · THÈME DEFAULT"));
        assert!(source.contains("counter(page).display()"));
        assert!(source.contains("#set heading(numbering: none)"));
        assert!(source.contains("#show heading: set text(font:"));
        assert!(!source.contains("#set heading(numbering: none, font:"));
        assert!(source.contains("#box(fill: rgb(\"#EAF3F2\")"));
        assert!(source.contains("weight: \"bold\", fill: rgb("));
        assert!(source.contains("#text(\"Concept\", weight: \"bold\", fill: rgb("));
        assert!(!source.contains(r##"#text("Définition", weight: "bold""##));
    }

    #[test]
    fn typst_renderer_does_not_repeat_category_prefix_inside_item_cards() {
        let source = render_typst_source(
            &document("Définition : une variable aléatoire associe une valeur à chaque issue."),
            &PdfTheme::default(),
        )
        .expect("source Typst");
        assert!(!source.contains(r##"#text("Définition", weight: "bold""##));
        assert!(source.contains("une variable aléatoire associe une valeur à chaque issue."));
    }

    #[test]
    fn paper_sizes_use_names_typst_accepts() {
        // Typst refuse « letter » : le format US Letter s'appelle « us-letter ».
        assert_eq!(paper_size_name(crate::PaperSize::A4), "a4");
        assert_eq!(paper_size_name(crate::PaperSize::A5), "a5");
        assert_eq!(paper_size_name(crate::PaperSize::Letter), "us-letter");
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
