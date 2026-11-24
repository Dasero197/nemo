# Templates PDF Typst

Ce document explique comment un utilisateur avancé personnalise la composition des documents Nemo. Le renderer intégré, les thèmes TOML bornés et le contrat des templates personnalisés sont disponibles au patch 065.

## Deux niveaux de personnalisation

- `theme.toml` sert à régler les styles, sans écrire de code : page, marges, polices, tailles, couleurs, colonnes et disposition des types d'éléments.
- `template.typ` sert à modifier la composition de façon avancée. C'est un programme Typst, pas un simple fichier de variables.

Un utilisateur ordinaire n'a besoin que du thème TOML. Les templates sont destinés aux personnes qui souhaitent personnaliser la hiérarchie, l'ordre ou la structure des pages.

Le patch 064 fournit `nemo build --format typst --output document.typ [--theme-file theme.toml]` pour écrire la source sans compiler. Le patch 065 ajoute `nemo build --format pdf [--output document.pdf] [--theme academic]` ainsi que `nemo pdf theme list|init|validate`. La compilation nécessite le binaire `typst` dans `PATH`. Depuis le patch 066, chaque PDF est accompagné de `document.pdf.manifest.json`, qui consigne les entrées de génération et les empreintes des fichiers produits/utilisés.

Le thème TOML utilise les tables `[theme]`, `[page]`, `[typography]`, `[colors]` et `[elements.<category>]`. Le schéma actuel est volontairement borné : formats A4/A5/Letter, orientation portrait/paysage, longueurs en `pt`, `mm`, `cm` ou `in`, couleurs `#RRGGBB`, colonnes de 1 à 4 et dispositions `auto`, `card`, `formula_block` ou `code_block`. Le nom de police est traité comme une valeur textuelle ; Nemo ne télécharge pas de police.

## Contrat de données

Nemo normalise le digest approuvé avant de le transmettre à Typst. Le template ne reçoit pas d'objet Rust, d'accès SQLite ou de chemin arbitraire du vault.

Pour la compilation avec templates personnalisés, trois modules sont exposés dans le répertoire de staging :

- `document_data.typ`, qui déclare `doc` ;
- `theme_data.typ`, qui déclare `theme` ;
- `nemo_kit.typ`, qui expose les composants graphiques de Nemo sous `kit`.

Le fichier `template.typ` exporte la fonction `render(doc, theme, kit)`. Le point d'entrée généré appelle cette fonction avec les trois objets normalisés ; le template ne doit pas l'appeler lui-même.

## Exemple minimal

```typst
#import "document_data.typ": doc
#import "theme_data.typ": theme
#import "nemo_kit.typ": kit

#let render(doc, theme, kit) = {
  set page(
    paper: theme.page.size,
    flipped: theme.page.orientation == "landscape",
    margin: theme.page.margins,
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
```

Le template choisit où placer les éléments en parcourant `doc.sections`. Les fonctions du kit sont des valeurs de dictionnaire Typst et s'appellent avec la syntaxe `(kit.nom_de_fonction)(...)`. Pour un rendu particulier, le template peut appeler `(kit.formula_block)(item)`, `(kit.definition_card)(item)` ou un autre composant. Il peut aussi définir ses propres composants Typst et les appeler depuis `render` :

```typst
#let my_definition_card(item) = block(
  fill: rgb("#eef3f8"),
  inset: 10pt,
  radius: 4pt,
)[
  #text(weight: "bold")[#item.category]
  #parbreak()
  #text(item.content)
]

#let render(doc, theme, kit) = {
  (kit.title_page)(doc.metadata)
  for section in doc.sections {
    (kit.section_heading)(section.title)
    for item in section.items {
      if item.category == "definition" {
        my_definition_card(item)
      } else {
        (kit.render_item)(item, layout: "auto")
      }
    }
  }
}
```

## Objet `doc`

`doc.metadata` contient au minimum le titre, le cours, la séance, la date, le run digest et la révision approuvée.

`doc.sections` est une séquence ordonnée. Le modèle actuel expose pour chaque section sa catégorie, son titre et ses éléments. Chaque élément expose `id`, `category`, le contenu sélectionné par `--detail-level`, le contenu canonique, le LaTeX, l'explication, les finalités, l'importance, `topic_ids` et les preuves. Le document normalisé est à la version de schéma 2.

Une preuve expose seulement les métadonnées de provenance disponibles : identifiant et titre de la ressource (si résolu dans le cours), séance, page ou intervalle temporel, extrait si présent. L'identifiant source est conservé même lorsque le titre est affiché. Le template ne doit pas fabriquer de référence.

## Composants du kit

Composants prévus :

- `title_page(metadata)` ;
- `table_of_contents(sections)` ;
- `section_heading(title, level)` ;
- `render_item(item, layout)` ;
- `definition_card(item)` ;
- `essential_note(item)` ;
- `formula_block(item)` ;
- `example_block(item)` ;
- `exercise_block(item)` ;
- `question_block(item)` ;
- `command_block(item)` ;
- `glossary_table(items)` ;
- `source_reference(evidence)`.

Le kit livré exporte les composants ci-dessus. Les clés des dictionnaires sont des valeurs Typst ; les appels aux fonctions doivent donc être parenthésés comme dans l'exemple.

## Règles importantes

- Un template n'ajoute pas de contenu au digest ; il en contrôle uniquement la présentation.
- Un élément filtré par `--include` / `--exclude` n'est pas accessible dans l'objet documentaire.
- Le contenu canonique et les preuves restent disponibles même si une version compacte est affichée.
- Les commandes, expressions LaTeX, données d'exercices et réponses ne peuvent pas être approximées par le thème.
- Un template personnalisé est du code et doit être vérifié avant compilation.
- Typst compile sans shell avec `--root` limité au répertoire de staging. Les imports de packages `@namespace/name` sont refusés ; seuls les modules locaux générés sont disponibles. Voir [la documentation Typst sur les chemins et les racines](https://typst.app/docs/reference/foundations/path/).
- Les assets copiés dans le staging sont limités aux images PNG/JPEG/SVG et polices TTF/OTF, sans liens symboliques, avec des limites de taille et de nombre. Les fichiers Typst et WebAssembly ne sont pas acceptés comme assets.
- Un délai maximal borne la compilation. Le PDF et son manifeste JSON sidecar sont écrits dans des fichiers temporaires au voisinage de la destination, contrôlés, puis publiés sans écrasement. Une destination déjà utilisée par le PDF ou le manifeste bloque l'export.

## Présentation du thème intégré

Le thème intégré privilégie une mise en page éditoriale sobre : titre compact, hiérarchie de sections numérotées, cartes discrètes pour les contenus, différenciation visuelle des incertitudes, blocs dédiés aux commandes et formules, et références de provenance placées au plus près de l'élément. Le pied de page rappelle le titre du document et la pagination. Un sommaire est ajouté automatiquement pour les documents comportant au moins quatre sections.

Les composants gardent le texte et les preuves fournis par le document normalisé ; ils ne reformulent pas les données. Les extraits de source restent distingués du contenu pédagogique. Les styles du kit intégré utilisent une palette fixe et neutre ; les thèmes personnalisés peuvent remplacer la composition complète via `template.typ`.
