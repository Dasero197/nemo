#let render(doc, theme, kit) = {
  set page(
    paper: theme.page.size,
    flipped: theme.page.orientation == "landscape",
    margin: (
      top: theme.page.margins.top,
      bottom: theme.page.margins.bottom,
      left: theme.page.margins.left,
      right: theme.page.margins.right,
    ),
    header: context [
      #align(left)[
        #text("NEMO  /  SUPPORT PÉDAGOGIQUE", size: 7.5pt, weight: "medium", fill: rgb(theme.colors.accent))
      ]
    ],
    footer: context [
      #grid(
        columns: (1fr, 1fr),
        gutter: 8pt,
        [#text(doc.metadata.title, size: 7pt, fill: rgb(theme.colors.text))],
        [#align(right)[#text("Page " + counter(page).display(), size: 7pt, fill: rgb(theme.colors.text))]],
      )
    ],
  )
  set text(
    font: theme.typography.body_font,
    size: theme.typography.body_size,
    fill: rgb(theme.colors.text),
  )
  set par(
    leading: (theme.typography.line_spacing - 1) * 1em,
    spacing: theme.typography.paragraph_spacing,
    first-line-indent: 0pt,
    justify: false,
  )
  set heading(numbering: "1.")

  (kit.title_page)(doc.metadata)
  if doc.sections.len() >= 4 {
    pagebreak()
    (kit.table_of_contents)(doc.sections)
    pagebreak()
  }

  for section in doc.sections {
    (kit.section_heading)(section.title)
    for item in section.items {
      (kit.render_item)(
        item,
        layout: theme.elements.at(item.category, default: (layout: "auto",)).layout,
      )
      v(theme.elements.at(item.category, default: (spacing: 8pt,)).spacing)
    }
  }
}
