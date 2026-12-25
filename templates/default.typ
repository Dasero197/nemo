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
      #grid(
        columns: (1fr, auto),
        gutter: 8pt,
        [#text("NEMO", size: 8pt, weight: "bold", fill: rgb("#176B68"))],
        [#text("SUPPORT PÉDAGOGIQUE", size: 6.8pt, weight: "medium", fill: rgb("#71808C"))],
      )
      #v(4pt)
      #line(length: 100%, stroke: 0.5pt + rgb("#DCE5E8"))
    ],
    footer: context [
      #line(length: 100%, stroke: 0.5pt + rgb("#DCE5E8"))
      #v(5pt)
      #grid(
        columns: (1fr, auto),
        gutter: 8pt,
        [#text("GÉNÉRÉ AVEC NEMO · THÈME " + upper(theme.name), size: 6.8pt, weight: "bold", fill: rgb("#176B68"))],
        [#text("PAGE", size: 6.5pt, weight: "bold", fill: rgb("#71808C")) #h(3pt) #counter(page).display()],
      )
    ],
  )
  set document(title: doc.metadata.title)
  set text(
    lang: "fr",
    font: (theme.typography.body_font, "DejaVu Sans"),
    size: theme.typography.body_size,
    fill: rgb(theme.colors.text),
  )
  show raw: set text(font: ("DejaVu Sans Mono", "DejaVu Sans"))
  show raw: set text(lang: "zxx")
  show regex("[^\\s/\\-]{30,}"): it => context { if text.lang == "zxx" { it } else { it.text.clusters().join(sym.zws) } }
  set heading(numbering: none)
  show heading: set text(
    font: (theme.typography.heading_font, theme.typography.body_font, "DejaVu Sans"),
    weight: "bold",
  )
  set par(
    leading: (theme.typography.line_spacing - 1) * 1em,
    spacing: theme.typography.paragraph_spacing,
    first-line-indent: 0pt,
    justify: false,
  )

  (kit.title_page)(doc.metadata, title_size: theme.typography.heading_size * 1.28)
  for section in doc.sections {
    (kit.section_heading)(section.title, size: theme.typography.heading_size * 0.85)
    for item in section.items {
      (kit.render_item)(
        item,
        layout: theme.elements.at(item.category, default: (layout: "auto")).layout,
      )
      v(theme.elements.at(item.category, default: (spacing: 8pt)).spacing)
    }
  }
}
