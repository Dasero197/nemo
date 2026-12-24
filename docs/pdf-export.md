# Export PDF et personnalisation Typst

Cette page décrit le flux d'export actuel, le modèle documentaire produit à
partir du digest approuvé et la personnalisation des thèmes et templates.

## Générer un export

`nemo build list-elements [séance]` affiche le catalogue des éléments approuvés.
`nemo build [séance] --format typst --output support.typ` écrit une source
Typst ; `nemo build [séance] --format pdf --output support.pdf` compile un PDF.
La compilation PDF nécessite l'exécutable `typst` dans `PATH`. Typst est une
dépendance `Optional` du catalogue : `nemo doctor` vérifie sa disponibilité et
`nemo deps tools install typst` propose une installation lorsqu'une source est prise
en charge pour la plateforme courante. Une installation manuelle reste
possible. Nemo ne remplace pas une destination existante et accompagne chaque
PDF d'un manifeste JSON `support.pdf.manifest.json`.

Le document est construit par `nemo-export` depuis les éléments approuvés et
les métadonnées fournies par `nemo-app`. Le crate d'export n'accède ni à SQLite
ni au vault et n'appelle aucun fournisseur IA.

## Contenu et sélection

Le catalogue n'expose que les catégories possédant au moins un élément
approuvé. Les identifiants stables comprennent `course_outline`, `section`,
`summary`, `definition`, `formula`, `example`, `exercise`,
`professor_emphasis`, `uncertainty`, `glossary_entry`, `flashcard_draft`,
`question_draft`, `essential_point`, `comprehension_question`, `application`,
`key_command`, `comparison`, `exam_guidance`, `revision_checklist`,
`principle`, `prerequisite`, `theorem_or_law`, `assumption`, `proof_outline`,
`algorithm`, `procedure`, `workflow_step`, `case_study`, `counterexample`,
`analogy`, `limitation`, `trade_off` et `common_pitfall` (33 catégories).
Les éléments en attente, rejetés ou non pris en charge ne sont pas exportés.

Les profils sont des sélections de catégories, pas des niveaux de densité :

- `essential` : points essentiels, définitions, formules, commandes clés, emphases du professeur, principes et théorèmes ou lois ;
- `understanding` : plan, sections, résumés, définitions, formules, exemples, comparaisons, questions de compréhension, glossaire, principes, prérequis, théorèmes ou lois, hypothèses, esquisses de preuve, études de cas, contre-exemples, analogies, limites, compromis et pièges courants ;
- `practice` : exemples, exercices, applications, commandes clés, formules, algorithmes, procédures, étapes de démarche, études de cas et pièges courants ;
- `exam` : points essentiels, résumés, définitions, formules, emphases, questions de compréhension, conseils d'évaluation, listes de révision, questions proposées, exemples, exercices, principes, prérequis, théorèmes ou lois, limites, compromis, pièges courants et contre-exemples ;
- `complete` : toutes les catégories disponibles.

Sans option explicite, `understanding` est utilisé. `--include` remplace le
profil ; `--exclude` retire des catégories du profil. Ces options sont
mutuellement exclusives. Les noms inconnus, doublons, listes mal formées ou
sélections finales vides sont refusés.

`--detail-level compact|standard|detailed` choisit une représentation, sans
filtrer les catégories. Le document conserve le contenu canonique, les preuves
et leur provenance même lorsqu'une variante compacte ou détaillée est affichée.
Le modèle normalisé contient la version de schéma, les métadonnées du cours,
de la séance, du run et de la revue, les catégories sélectionnées, les sections
ordonnées et les éléments avec leurs preuves.

Les limites du modèle (notamment le nombre maximal d'éléments), les identifiants
dupliqués, les métadonnées invalides et les catégories indisponibles sont
validés avant le rendu. Le manifeste garde les informations de génération,
le thème et ses empreintes, la version de Typst et l'empreinte/taille du PDF.

Le thème intégré `default` utilise une typographie sans empattement Inter, une
hiérarchie de titres dimensionnée par le thème et sans répétition du libellé de catégorie dans chaque carte,
des badges discrets pour l'importance, les finalités et les notions, ainsi que
des références documentaires séparées du contenu principal. Les libellés
introduisant une définition ou une précision avant `:` sont mis en évidence.
Chaque page porte l'identité Nemo, le nom du thème utilisé et son numéro. Les
cartes restent solidaires de leurs références pour éviter les blocs de sources
orphelins en haut d'une page suivante.

## Deux niveaux de personnalisation

- `theme.toml` sert à régler les styles, sans écrire de code : page, marges, polices, tailles, couleurs, colonnes et disposition des types d'éléments.
- `template.typ` sert à modifier la composition de façon avancée. C'est un programme Typst, pas un simple fichier de variables.

Un utilisateur ordinaire n'a besoin que du thème TOML. Les templates sont
destinés aux personnes qui souhaitent personnaliser la hiérarchie, l'ordre ou
la structure des pages. Les commandes de gestion sont
`nemo config pdf theme list|init|validate|demo`.

`nemo config pdf theme list` ignore les dossiers cachés (`.git`) et signale, avec
leur chemin, les autres entrées qui ne peuvent pas être un thème (nom hors
lettres, chiffres, `-` et `_`, ou lien symbolique) sans bloquer la liste. Un dossier
au nom valide mais sans `theme.toml` est signalé comme incomplet (clé `incomplete`
en JSON) : supprime-le, puis recrée le thème avec `nemo config pdf theme init <nom>`.

Dans un PDF, un mot de 30 signes ou plus sans espace, `/` ni `-` (hachage,
base64) reçoit des points de coupe invisibles pour tenir dans la carte ; copié
depuis le PDF, il peut contenir des espaces de largeur nulle, y compris dans les
blocs de code (sans cette coupe, un long jeton dépasserait de la page). Un template
personnalisé qui n'utilise pas le kit de Nemo doit prévoir sa propre règle.

`nemo config pdf theme demo` compile un PDF autonome avec le renderer intégré.
`nemo config pdf theme demo <nom>` charge le `theme.toml`, le `template.typ` et les
assets du thème installé, puis compile le même dataset de démonstration avec
ce template. Il n'existe pas de sélection globale persistée d'un template
installé : `nemo build --theme <nom>` choisit un thème pour cette commande
uniquement ; le nom doit donc être fourni explicitement pour prévisualiser un
template personnalisé. Sans nom, `demo` exerce le renderer intégré et son
thème TOML par défaut. Exemples :

```sh
nemo config pdf theme demo --open
nemo config pdf theme demo academic --output ./academic-preview.pdf --open
```

La sortie par défaut est `nemo-theme-demo.pdf` ou
`nemo-theme-demo-<nom>.pdf` dans le répertoire courant ; `--output PATH`
permet de choisir une autre destination et `--open` ouvre le PDF après sa
création. Comme pour les exports normaux, un PDF ou son manifeste existant
n'est jamais écrasé. Le manifeste sidecar permet également de vérifier le
thème, le template, ses assets et la version Typst utilisés.

Le dataset de démonstration est synthétique et autonome : il contient un
élément pour chacune des 33 catégories du contrat documentaire, les champs
optionnels (variantes compactes/détaillées, LaTeX, explication, importance,
finalités, sujets et preuves), plusieurs types de provenance (pages et
intervalles temporels), plusieurs ressources et plusieurs preuves pour un
même élément. Aucun vault, digest réel ou fournisseur IA n'est requis.
`nemo config pdf theme validate <nom>` compile également ce dataset complet dans un
répertoire temporaire, sans publier de PDF dans le répertoire courant.

Le thème TOML utilise les tables `[theme]`, `[page]`, `[typography]`, `[colors]` et `[elements.<category>]`. Le schéma actuel est volontairement borné : formats A4/A5/Letter, orientation portrait/paysage, longueurs en `pt`, `mm`, `cm` ou `in`, couleurs `#RRGGBB`, colonnes de 1 à 4 et dispositions `auto`, `card`, `formula_block` ou `code_block`. Le nom de police est traité comme une valeur textuelle ; Nemo ne télécharge pas de police.

### Polices

Un PDF n'utilise que des polices fournies avec Nemo et intégrées au fichier ;
le même document donne donc le même PDF sur toutes les machines :

- **Inter** pour le texte et les titres ;
- **DejaVu Sans**, uniquement pour les caractères absents d'Inter (symboles
  mathématiques comme ∈ ∀ ∃ ℝ ⊂ ∪) ;
- **DejaVu Sans Mono** pour les blocs de code et les formules LaTeX.

Typst est lancé avec `--ignore-system-fonts` et `--ignore-embedded-fonts` :
les polices installées sur la machine et celles embarquées dans Typst ne sont
jamais utilisées. Un thème personnalisé peut employer une autre police en
plaçant son fichier TTF ou OTF dans son dossier `assets/`. Une police
introuvable fait échouer l'export avec un message explicite, au lieu d'être
remplacée en silence. Typst n'avertit pas
quand un caractère n'a aucun glyphe : Nemo contrôle donc le texte avant la
compilation, d'après la table des caractères de chaque police (celles de Nemo et
celles du dossier `assets/` du thème). Si un titre, un contenu, une formule, une
explication ou une référence contient un caractère qu'aucune police ne couvre
(chinois, japonais, coréen, devanagari, la plupart des emoji composés), le PDF
est refusé : le message liste les caractères (point de code) et l'élément
concerné, avec la commande qui corrige (`nemo review <run> edit <item-id>`,
`nemo session rename`, `nemo course rename`) ; une police plus large dans les
`assets/` d'un thème lève aussi le refus. Les liaisons d'emoji (U+200D) et les
sélecteurs de variante ne demandent aucun glyphe. Les polices `.ttf`, `.otf` et
les collections `.ttc` et `.otc` du thème sont lues. Une police que Nemo ne sait
pas lire (fichier abîmé, plus de 16 Mio) ne couvre rien dans le calcul et le
contrôle reste fait : si un caractère reste sans glyphe, le refus nomme aussi ce
fichier. Le texte d'origine d'un élément, affiché par le helper `glossary_table`
du kit, est contrôlé comme le contenu. Dans un bloc de code (commande clé,
expression LaTeX), le texte reste exact : les mots de 30 signes ou plus ne
reçoivent des points de coupe invisibles que dans la prose. Le manifeste liste les polices
fournies avec leur empreinte SHA-256 (`fonts`), et leurs licences (SIL OFL
1.1 pour Inter, Bitstream Vera pour DejaVu) sont livrées dans
`licenses/fonts/` des archives de release et copiées par les installateurs dans
le dossier `font-licenses`, à côté de `defaults.json`.

### Date et langue du PDF

La date de création inscrite dans le PDF est celle du run digest qui a produit
le contenu (à défaut, la date de la séance à minuit UTC) ; la variable
`SOURCE_DATE_EPOCH` de ton environnement est ignorée. Le PDF déclare la
langue française et porte le titre du document dans ses propriétés. Le
manifeste garde l'heure réelle de génération (`generated_at`).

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

Le template choisit où placer les éléments en parcourant `doc.sections`. Les
fonctions du kit sont des valeurs de dictionnaire Typst et s'appellent avec la
syntaxe `(kit.nom_de_fonction)(...)`. Pour un rendu particulier, le template
peut appeler `(kit.formula_block)(item)`, `(kit.definition_card)(item)` ou un
autre composant. Il peut aussi définir ses propres composants Typst et les
appeler depuis `render` :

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
