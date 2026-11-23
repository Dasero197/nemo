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
  )
  set text(
    font: theme.typography.body_font,
    size: theme.typography.body_size,
    fill: rgb(theme.colors.text),
  )
  (kit.title_page)(doc.metadata)
  for section in doc.sections {
    (kit.section_heading)(section.title)
    for item in section.items {
      (kit.render_item)(
        item,
        layout: theme.elements.at(item.category, default: (layout: "auto",)).layout,
      )
    }
  }
}
