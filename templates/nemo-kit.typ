#let accent = rgb("#245A8D")
#let accent-soft = rgb("#EAF1F7")
#let text-muted = rgb("#687583")
#let border = rgb("#D5DDE5")
#let card = rgb("#F6F8FA")
#let warning = rgb("#FFF4DF")

#let category_label(category) = {
  if category == "course_outline" { "Plan du cours" }
  else if category == "section" { "Section" }
  else if category == "summary" { "Résumé" }
  else if category == "definition" { "Définition" }
  else if category == "formula" { "Formule" }
  else if category == "example" { "Exemple" }
  else if category == "exercise" { "Exercice" }
  else if category == "professor_emphasis" { "À retenir du cours" }
  else if category == "uncertainty" { "À clarifier" }
  else if category == "glossary_entry" { "Glossaire" }
  else if category == "flashcard_draft" { "Carte mémoire" }
  else if category == "question_draft" { "Question proposée" }
  else if category == "essential_point" { "Point essentiel" }
  else if category == "comprehension_question" { "Compréhension" }
  else if category == "application" { "Application" }
  else if category == "key_command" { "Commande / syntaxe" }
  else if category == "comparison" { "Comparaison" }
  else if category == "exam_guidance" { "Conseil d'examen" }
  else if category == "revision_checklist" { "Checklist de révision" }
  else { category }
}

#let title_page(metadata) = {
  v(1.2em)
  block(
    fill: accent-soft,
    stroke: (left: 3pt + accent),
    inset: (x: 16pt, y: 15pt),
    radius: 4pt,
  )[
    #text("SUPPORT DE RÉVISION", size: 8pt, weight: "bold", fill: accent)
    #v(8pt)
    #text(metadata.title, size: 23pt, weight: "bold", fill: accent)
    #v(9pt)
    #if metadata.course_title != none {
      text(metadata.course_title, size: 12pt, weight: "medium")
      v(3pt)
    }
    #if metadata.session_title != none {
      text(metadata.session_title, size: 10pt)
      v(3pt)
    }
    #if metadata.session_date != none {
      text(metadata.session_date, size: 9pt, fill: text-muted)
    }
  ]
  v(8pt)
  text("Document construit à partir du digest approuvé", size: 8pt, fill: text-muted)
  text("Révision " + str(metadata.review_revision), size: 8pt, fill: text-muted)
  v(1em)
}

#let table_of_contents(sections) = {
  heading(level: 1)[Sommaire]
  for section in sections {
    grid(
      columns: (1fr, auto),
      gutter: 8pt,
      [#text(section.title, weight: "medium")],
      [#text(str(section.items.len()) + " élément(s)", size: 8pt, fill: text-muted)],
    )
    line(length: 100%, stroke: 0.35pt + border)
    v(4pt)
  }
}

#let section_heading(title, level: 2) = {
  v(5pt)
  heading(level: level)[#text(title, fill: accent)]
  v(2pt)
}

#let source_reference(evidence) = {
  if evidence.len() > 0 {
    v(5pt)
    line(length: 100%, stroke: 0.35pt + border)
    v(3pt)
    text("Sources", size: 7.5pt, weight: "bold", fill: text-muted)
    for source in evidence {
      let title = source.at("resource_title", default: none)
      let label = if title == none { source.resource_id } else { title + " · " + source.resource_id }
      let page_number = source.at("page_number", default: none)
      let start_ms = source.at("start_ms", default: none)
      let quote_or_excerpt = source.at("quote_or_excerpt", default: none)
      let location = if page_number != none {
        "p. " + str(page_number)
      } else if start_ms != none {
        "timecode " + str(start_ms) + " ms"
      } else {
        none
      }
      text(label, size: 7.5pt, fill: text-muted)
      if location != none {
        text(" — " + location, size: 7.5pt, fill: text-muted)
      }
      if quote_or_excerpt != none {
        v(2pt)
        block(inset: (left: 6pt, right: 3pt), stroke: (left: 1pt + border))[
          text(quote_or_excerpt, size: 7.5pt, fill: text-muted)
        ]
      }
    }
  }
}

#let item_labels(item) = {
  let purposes = item.purposes.map(str).join(" · ")
  if item.importance == none { purposes }
  else if purposes == "" { str(item.importance) }
  else { str(item.importance) + " · " + purposes }
}

#let render_item(item, layout: "auto") = {
  let effective_layout = if layout == "auto" {
    if item.category == "formula" { "formula_block" }
    else if item.category == "key_command" { "code_block" }
    else { "card" }
  } else { layout }
  block(
    inset: (x: 9pt, y: 8pt),
    radius: 3pt,
    fill: if item.category == "uncertainty" { warning } else { card },
    stroke: 0.45pt + border,
  )[
    #text(category_label(item.category), size: 8pt, weight: "bold", fill: accent)
    #if item_labels(item) != "" {
      v(3pt)
      text(item_labels(item), size: 7.5pt, fill: text-muted)
    }
    v(4pt)
    #if effective_layout == "code_block" {
      block(fill: rgb("#EEF1F4"), inset: 6pt, radius: 2pt)[
        raw(item.content, block: true)
      ]
    } else if effective_layout == "formula_block" {
      align(center)[#text(item.content, weight: "medium")]
    } else {
      text(item.content)
    }
    #if item.latex != none {
      v(5pt)
      align(center)[#raw(item.latex, block: true)]
    }
    #if item.explanation != none {
      v(4pt)
      text(item.explanation, size: 9pt)
    }
    #source_reference(item.evidence)
  ]
}

#let definition_card(item) = render_item(item, layout: "card")
#let essential_note(item) = render_item(item, layout: "card")
#let formula_block(item) = render_item(item, layout: "formula_block")
#let example_block(item) = render_item(item, layout: "card")
#let exercise_block(item) = render_item(item, layout: "card")
#let question_block(item) = render_item(item, layout: "card")
#let command_block(item) = render_item(item, layout: "code_block")
#let glossary_table(items) = table(
  columns: (1fr, 2fr),
  stroke: 0.4pt + border,
  inset: 5pt,
  table.header(
    table.cell(fill: accent-soft)[*Notion*],
    table.cell(fill: accent-soft)[*Définition*],
  ),
  ..items.map(item => (
    item.content,
    if item.explanation == none { item.canonical_content } else { item.explanation },
  )).flatten(),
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
