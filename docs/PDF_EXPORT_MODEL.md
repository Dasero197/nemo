# Modèle documentaire PDF — patch 062

Ce document décrit le premier contrat exécutable du futur export PDF. Le patch 062 ne compile pas encore Typst et n'ajoute pas de commande de génération : il rend déterministes le catalogue, la sélection et la normalisation documentaire.

## Responsabilités

`nemo-app` reste responsable de charger le run et la révision de revue courante. Il transmet au crate `nemo-export` les éléments du digest avec leur état de revue et les métadonnées de cours/séance/run. `nemo-export` ne lit ni SQLite ni le vault, ne contacte aucun fournisseur IA et ne décide jamais qu'un élément est approuvé.

Le pipeline cible est :

1. charger une révision de revue du digest ;
2. construire le catalogue à partir des seuls éléments approuvés ;
3. résoudre le profil et les filtres ;
4. choisir la représentation selon le niveau de détail ;
5. construire `ApprovedDigestDocument` avec le contenu canonique et les preuves ;
6. transmettre ce modèle au moteur de rendu Markdown/Typst (incrément ultérieur).

## Catégories publiques

Les identifiants sont stables, en `snake_case`, et correspondent au type du digest :

`course_outline`, `section`, `summary`, `definition`, `formula`, `example`, `exercise`, `professor_emphasis`, `uncertainty`, `glossary_entry`, `flashcard_draft`, `question_draft`, `essential_point`, `comprehension_question`, `application`, `key_command`, `comparison`, `exam_guidance`, `revision_checklist`.

Le catalogue ne présente que les catégories possédant au moins un élément approuvé. Il donne le nombre approuvé par catégorie et expose séparément les nombres en attente, rejetés et non pris en charge. Les éléments en attente, rejetés ou non pris en charge ne sont jamais exportés.

## Profils

Les profils sont des ensembles de catégories, pas des niveaux de densité :

- `essential` : points essentiels, définitions, formules, commandes clés et emphases du professeur ;
- `understanding` : plan, sections, résumés, définitions, formules, exemples, comparaisons, questions de compréhension et glossaire ;
- `practice` : exemples, exercices, applications, commandes clés et formules ;
- `exam` : points essentiels, résumés, définitions, formules, emphases, questions de compréhension, conseils d'évaluation, listes de révision, questions proposées, exemples et exercices ;
- `complete` : toutes les catégories disponibles.

Sans option explicite, le profil par défaut est `understanding`. Un profil ne réclame jamais une catégorie absente : il est intersecté avec le catalogue réel.

## Filtres explicites

`--include category1,category2` remplace la sélection du profil.

`--exclude category1,category2` retire les catégories de la sélection du profil.

Les deux options sont mutuellement exclusives. Les noms inconnus, doublons, listes vides/mal formées et catégories absentes du digest approuvé provoquent une erreur explicite. Les filtres sont limités à 64 catégories. Une sélection finale vide est refusée.

## Niveau de détail

`compact`, `standard` et `detailed` ne filtrent pas les catégories :

- `compact` utilise `presentation.compact` lorsqu'elle existe ; sinon le contenu canonique ;
- `standard` utilise toujours le contenu canonique ;
- `detailed` utilise `presentation.detailed` lorsqu'elle existe ; sinon le contenu canonique.

Le modèle documentaire conserve toujours `canonical_content`, même lorsqu'une variante est sélectionnée. Les formules LaTeX, explications, finalités, importance, topics et preuves restent distincts et inchangés.

## Modèle normalisé

`ApprovedDigestDocument` expose :

- `document_schema_version` ;
- `metadata` : titre, cours, séance, date, référence du run, version du digest et révision de revue ;
- `profile`, `detail_level` et `selected_categories` ;
- `sections` ordonnées selon l'ordre stable des catégories ;
- chaque `DocumentItem` : ID, catégorie, contenu canonique, contenu sélectionné, LaTeX, explication, finalités, importance, topics et preuves.

Chaque preuve conserve l'identifiant de ressource, la séance éventuelle, la page ou l'intervalle temporel et l'extrait. Les titres de ressources pourront être enrichis par `nemo-app` lors de l'intégration sans que `nemo-export` accède au stockage.

## Limites et erreurs

Le modèle refuse plus de 500 éléments, des IDs dupliqués, des métadonnées invalides, une version de digest non prise en charge, des catégories inconnues/indisponibles et une sélection vide. Les limites sont vérifiées avant le rendu.

## Intégration CLI — patch 063

`nemo build [séance] --format pdf --list-elements` charge le dernier run réussi de la séance et affiche le catalogue calculé depuis sa révision de revue courante. Les options `--profile`, `--include`, `--exclude` et `--detail-level` résolvent et affichent la sélection sans produire de fichier. La sortie JSON expose le même catalogue et les catégories sélectionnées.

## Thème et source Typst — patch 064

`nemo build [séance] --format typst --output support.typ` construit `ApprovedDigestDocument` depuis les éléments approuvés et écrit une source Typst déterministe sans écraser un fichier existant. `--theme-file chemin/theme.toml` sélectionne un thème TOML local ; sans cette option, Nemo utilise le thème intégré. Les valeurs du thème sont validées et les contenus du digest sont encodés comme chaînes Typst : ils ne deviennent pas du code exécutable.

## Compilation PDF et templates — patch 065

`nemo build [séance] --format pdf [--output support.pdf] [--theme academic]` compile un PDF avec Typst. Sans `--output`, Nemo crée dans le répertoire courant un nom PDF unique contenant la référence de séance, la révision de revue et un horodatage. Un export existant n'est jamais remplacé. Typst doit être installé et accessible dans `PATH`. La sortie terminal affiche aussi une commande `nemo open` copiable; `--open` ouvre directement le fichier.

Les thèmes personnalisés sont installés sous le répertoire de configuration utilisateur avec `nemo pdf theme init|list|validate`. Un thème inclut `theme.toml`, `template.typ` et un répertoire `assets` facultatif. `--theme` charge le thème et son template ; `--theme-file` continue de charger un TOML local avec le renderer intégré.

Le template reçoit `doc`, `theme` et `kit` depuis des modules générés. Typst compile dans un staging temporaire avec une racine restreinte ; les imports de packages Typst sont refusés, les assets sont bornés et le PDF n'est publié qu'après vérification de son en-tête et de son marqueur final.

## Manifeste d'export — patch 066

Chaque PDF est accompagné d'un manifeste JSON sidecar nommé `support.pdf.manifest.json`. La génération refuse l'écrasement du PDF comme celui de son manifeste ; la CLI JSON et la sortie terminal donnent le chemin du sidecar.

Le manifeste versionné conserve les métadonnées du digest et de la revue, le profil, le niveau de détail, les catégories sélectionnées, les identifiants et titres de ressources cités, le thème et son empreinte SHA-256, le type et l'empreinte du template personnalisé, la version de Typst, ainsi que l'empreinte SHA-256 et la taille du PDF. Chaque asset de thème est listé par chemin relatif, taille et empreinte. `nemo-app` enrichit les preuves depuis les ressources du cours sans modifier leur identifiant source. Les tests visuels et le durcissement PDF restent des incréments ultérieurs. La gestion académique reste reportée.

Chaque sortie PDF ou source Typst produite par `nemo build` est aussi inscrite dans `.nemo/exports/builds/<identifiant-du-cours>/` dans le vault. `nemo build --list-builds --course <cours>` liste les fichiers, leur disponibilité et la commande pour les ouvrir. Les exports antérieurs à ce catalogue ne sont pas indexés automatiquement.
