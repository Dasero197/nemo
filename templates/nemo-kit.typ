#let title_page(metadata) = align(center)[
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
