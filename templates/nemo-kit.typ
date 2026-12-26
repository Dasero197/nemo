#let ink = rgb("#24313D")
#let accent = rgb("#176B68")
#let accent-soft = rgb("#EAF3F2")
#let text-muted = rgb("#71808C")
#let border = rgb("#DCE5E8")
#let card = rgb("#FFFFFF")
#let soft = rgb("#F5F8F9")
#let warning = rgb("#FFF7E8")
#let warning-accent = rgb("#B7791F")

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
  else if category == "principle" { "Principe" }
  else if category == "prerequisite" { "Prérequis" }
  else if category == "theorem_or_law" { "Théorème" }
  else if category == "assumption" { "Hypothèse" }
  else if category == "proof_outline" { "Démonstration" }
  else if category == "algorithm" { "Algorithme" }
  else if category == "procedure" { "Procédure" }
  else if category == "workflow_step" { "Étape" }
  else if category == "case_study" { "Étude de cas" }
  else if category == "counterexample" { "Contre-exemple" }
  else if category == "analogy" { "Analogie" }
  else if category == "limitation" { "Limite" }
  else if category == "trade_off" { "Compromis" }
  else if category == "common_pitfall" { "Piège courant" }
  else { category }
}

#let category_heading_label(category) = {
  if category == "course_outline" { "Plan du cours" }
  else if category == "section" { "Sections" }
  else if category == "summary" { "Résumés" }
  else if category == "definition" { "Définitions" }
  else if category == "formula" { "Formules" }
  else if category == "example" { "Exemples" }
  else if category == "exercise" { "Exercices" }
  else if category == "professor_emphasis" { "Points soulignés par le professeur" }
  else if category == "uncertainty" { "Points à clarifier" }
  else if category == "glossary_entry" { "Glossaire" }
  else if category == "flashcard_draft" { "Cartes mémoire proposées" }
  else if category == "question_draft" { "Questions proposées" }
  else if category == "essential_point" { "Points essentiels" }
  else if category == "comprehension_question" { "Questions de compréhension" }
  else if category == "application" { "Applications pratiques" }
  else if category == "key_command" { "Commande / syntaxe" }
  else if category == "comparison" { "Comparaisons" }
  else if category == "exam_guidance" { "Conseils d'examen" }
  else if category == "revision_checklist" { "Listes de révision" }
  else if category == "principle" { "Principes fondamentaux" }
  else if category == "prerequisite" { "Prérequis" }
  else if category == "theorem_or_law" { "Théorèmes et lois" }
  else if category == "assumption" { "Hypothèses" }
  else if category == "proof_outline" { "Ébauche de démonstration" }
  else if category == "algorithm" { "Algorithmes" }
  else if category == "procedure" { "Procédures" }
  else if category == "workflow_step" { "Étapes de workflow" }
  else if category == "case_study" { "Études de cas" }
  else if category == "counterexample" { "Contre-exemples" }
  else if category == "analogy" { "Analogies" }
  else if category == "limitation" { "Limites" }
  else if category == "trade_off" { "Compromis" }
  else if category == "common_pitfall" { "Pièges courants" }
  else { category }
}

#let enriched-fill = rgb("#F5F3FF")
#let enriched-accent = rgb("#5B4BC4")

#let badge(label, tone: "neutral") = {
  let fill_color = if tone == "accent" { accent-soft }
    else if tone == "warning" { warning }
    else if tone == "enriched" { rgb("#EFEAFE") }
    else { soft }
  let text_color = if tone == "accent" { accent }
    else if tone == "warning" { warning-accent }
    else if tone == "enriched" { rgb("#4B3CA8") }
    else { text-muted }
  box(
    fill: fill_color,
    stroke: 0.35pt + border,
    inset: (x: 6pt, y: 2.5pt),
    radius: 3pt,
  )[
    #text(label, size: 6.8pt, weight: "bold", fill: text_color)
  ]
}

#let title_page(metadata, title_size: 23pt) = {
  v(8pt)
  block(
    breakable: false,
    fill: accent-soft,
    stroke: (left: 3pt + accent),
    inset: (x: 16pt, y: 14pt),
    radius: 6pt,
  )[
    #text("SUPPORT DE COURS", size: 7.5pt, weight: "bold", fill: accent)
    #v(6pt)
    #text(metadata.title, size: title_size, weight: "bold", fill: ink)
    #v(11pt)
    #grid(
      columns: (1fr, 1fr),
      gutter: 12pt,
      [
        #text("COURS", size: 6.5pt, weight: "bold", fill: text-muted)
        #v(2pt)
        #text(if metadata.course_title == none { "—" } else { metadata.course_title }, size: 9pt, weight: "medium", fill: ink)
      ],
      [
        #text("SÉANCE", size: 6.5pt, weight: "bold", fill: text-muted)
        #v(2pt)
        #text(if metadata.session_title == none { "—" } else { metadata.session_title }, size: 9pt, weight: "medium", fill: ink)
      ],
    )
    #v(8pt)
    #grid(
      columns: (1fr, 1fr),
      gutter: 12pt,
      [
        #text("DATE", size: 6.5pt, weight: "bold", fill: text-muted)
        #v(2pt)
        #text(if metadata.session_date == none { "—" } else { metadata.session_date }, size: 8pt, fill: ink)
      ],
      [
        #text("RÉVISION APPROUVÉE", size: 6.5pt, weight: "bold", fill: text-muted)
        #v(2pt)
        #text("Révision " + str(metadata.review_revision), size: 8pt, fill: ink)
      ],
    )
    #v(7pt)
    #text("Digest · " + metadata.digest_run_ref, size: 6.5pt, fill: text-muted)
  ]
  v(8pt)
}

#let table_of_contents(sections) = {
  heading(level: 1)[Sommaire]
  for (index, section) in sections.enumerate() {
    grid(
      columns: (1fr, auto),
      gutter: 8pt,
      [#text(section.title, weight: "medium", fill: ink)],
      [#text(str(section.items.len()) + " élément(s)", size: 7pt, fill: text-muted)],
    )
    line(length: 100%, stroke: 0.4pt + border)
    v(5pt)
  }
}

#let section_heading(title, level: 2, size: 15pt) = {
  v(8pt)
  // `sticky` rattache le titre à ce qui suit : jamais seul en pied de page.
  block(
    inset: (left: 8pt, y: 2pt),
    stroke: (left: 2.2pt + accent),
    sticky: true,
    below: 4pt,
  )[
    #heading(level: level, numbering: none)[
      #text(title, size: size, weight: "bold", fill: ink)
    ]
  ]
}

#let item_badges(item) = {
  let tags = ()
  // Même provenance que le rendu intégré : un complément IA reste identifiable.
  if item.origin_type == "ai_enriched" {
    tags.push((label: "COMPLÉMENT IA · HORS SOURCES", tone: "enriched"))
  } else if item.origin_type == "source_synthesized" {
    tags.push((label: "SYNTHÈSE SOURCES", tone: "neutral"))
  }
  if item.importance != none {
    tags.push((
      label: if item.importance == "essential" { "ESSENTIEL" }
        else if item.importance == "important" { "IMPORTANT" }
        else { "COMPLÉMENTAIRE" },
      tone: "accent",
    ))
  }
  for purpose in item.purposes {
    tags.push((
      label: if purpose == "memorize" { "À MÉMORISER" }
        else if purpose == "understand" { "À COMPRENDRE" }
        else if purpose == "apply" { "À APPLIQUER" }
        else if purpose == "revise" { "À RÉVISER" }
        else { "PRÉPARATION ÉVALUATION" },
      tone: "neutral",
    ))
  }
  for topic in item.topic_ids {
    tags.push((label: "NOTION · " + topic, tone: "neutral"))
  }
  if tags.len() > 0 {
    [
      #for tag in tags {
        badge(tag.label, tone: tag.tone)
        h(4pt)
      }
    ]
    v(6pt)
  }
}

#let is_label_shaped(label) = {
  label.len() > 0 and label.codepoints().len() <= 40 and not label.contains(regex("[.,;!?()…]"))
}

#let lead_content(value, category) = {
  let split = value.match(regex("^([^:\\n]*?)( ?: )([\\s\\S]*)$"))
  if split == none {
    text(value, fill: ink)
  } else {
    let label = split.captures.at(0).trim()
    let separator = split.captures.at(1)
    let remainder = split.captures.at(2)
    if label == category_label(category) or label == category_heading_label(category) {
      text(remainder, fill: ink)
    } else if is_label_shaped(label) {
      [
        #text(label, weight: "bold", fill: accent)#text(separator)#text(remainder, fill: ink)
      ]
    } else {
      text(value, fill: ink)
    }
  }
}

#let format_time(milliseconds) = {
  let minutes = calc.floor(milliseconds / 60000)
  let seconds = calc.floor(milliseconds / 1000) - minutes * 60
  let remainder = milliseconds - calc.floor(milliseconds / 1000) * 1000
  let seconds_text = if seconds < 10 { "0" + str(seconds) } else { str(seconds) }
  let remainder_text = if remainder < 10 { "00" + str(remainder) }
    else if remainder < 100 { "0" + str(remainder) }
    else { str(remainder) }
  let minutes_text = if minutes < 10 { "0" + str(minutes) } else { str(minutes) }
  minutes_text + ":" + seconds_text + "." + remainder_text
}

#let source_reference(evidence) = {
  if evidence.len() > 0 {
    v(7pt)
    block(
      breakable: false,
      fill: soft,
      inset: (x: 8pt, y: 6pt),
      radius: 4pt,
      stroke: 0.35pt + border,
    )[
      #text("RÉFÉRENCES", size: 6.5pt, weight: "bold", fill: text-muted)
      #v(4pt)
      #for (index, source) in evidence.enumerate() {
        let title = source.at("resource_title", default: none)
        let label = if title == none { source.resource_id } else { title }
        let page_number = source.at("page_number", default: none)
        let start_ms = source.at("start_ms", default: none)
        let end_ms = source.at("end_ms", default: none)
        let location = if page_number != none {
          "p. " + str(page_number)
        } else if start_ms != none {
          format_time(start_ms) + (if end_ms == none { "" } else { "–" + format_time(end_ms) })
        } else {
          none
        }
        grid(
          columns: (1fr, auto),
          gutter: 6pt,
          [
            #text(label, size: 7.5pt, weight: "medium", fill: ink)
            #linebreak()
            #text(source.resource_id, size: 6.2pt, fill: text-muted)
          ],
          [#if location != none [#badge(location, tone: "accent")]],
        )
        if source.at("quote_or_excerpt", default: none) != none {
          v(2pt)
          block(inset: (left: 6pt, right: 3pt), stroke: (left: 1pt + border))[
            #text(source.quote_or_excerpt, size: 7pt, style: "italic", fill: text-muted)
          ]
        }
        if index < evidence.len() - 1 {
          v(4pt)
          line(length: 100%, stroke: 0.3pt + border)
          v(4pt)
        }
      }
    ]
  }
}

#let render_item(item, layout: "auto") = {
  let effective_layout = if layout == "auto" {
    if item.category == "formula" { "formula_block" }
    else if item.category == "key_command" { "code_block" }
    else { "card" }
  } else { layout }
  let is_uncertain = item.category == "uncertainty"
  let is_enriched = item.origin_type == "ai_enriched"
  let edge_color = if is_enriched { enriched-accent } else if is_uncertain { warning-accent } else { accent }
  // Un mot de 30 signes ou plus sans espace, « / » ni « - » (hachage, base64)
  // se coupe en bout de ligne au lieu de sortir de la carte et de la page.
  // Le code (bloc ou expression) reste exact, quelle que soit la police du
  // thème : la langue « zxx » (sans contenu linguistique) le distingue de la prose.
  show raw: set text(lang: "zxx")
  show regex("[^\\s/\\-]{30,}"): it => context { if text.lang == "zxx" { it } else { it.text.clusters().join(sym.zws) } }
  block(
    breakable: false,
    inset: (x: 11pt, y: 9pt),
    radius: 5pt,
    fill: if is_enriched { enriched-fill } else if is_uncertain { warning } else { card },
    stroke: (left: 2pt + edge_color),
  )[
    #item_badges(item)
    #if effective_layout == "code_block" {
      block(fill: rgb("#F1F4F6"), inset: 8pt, radius: 4pt)[
        #raw(item.content, block: true)
      ]
    } else if effective_layout == "formula_block" {
      block(fill: accent-soft, inset: 9pt, radius: 4pt)[
        #text("FORMULE", size: 6.5pt, weight: "bold", fill: accent)
        #v(4pt)
        #align(center)[#lead_content(item.content, item.category)]
      ]
    } else {
      lead_content(item.content, item.category)
    }
    #if item.latex != none {
      v(6pt)
      block(fill: accent-soft, inset: 8pt, radius: 4pt)[
        #text("EXPRESSION", size: 6.5pt, weight: "bold", fill: accent)
        #v(3pt)
        #raw(item.latex, block: true)
      ]
    }
    #if item.explanation != none and not item.content.contains(item.explanation) {
      v(6pt)
      block(fill: soft, inset: 7pt, radius: 4pt)[
        #text("EXPLICATION", size: 6.5pt, weight: "bold", fill: text-muted)
        #v(2pt)
        #text(item.explanation, size: 9pt, fill: ink)
      ]
    }
    #if is_enriched {
      v(6pt)
      block(breakable: false, fill: rgb("#EFEAFE"), inset: (x: 8pt, y: 5pt), radius: 4pt, stroke: 0.35pt + rgb("#C8BDF5"))[
        #text("Complément généré par Nemo — non présent dans les sources fournies", size: 7pt, weight: "bold", fill: rgb("#4B3CA8"))
        #let derived = item.at("derived_from_item_ids", default: ())
        #if derived.len() > 0 {
          linebreak()
          text("Rattaché à : " + derived.join(", "), size: 6.5pt, fill: enriched-accent)
        }
      ]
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
