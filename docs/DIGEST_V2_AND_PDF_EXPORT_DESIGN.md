# Digest v2 et architecture de l'export PDF

**Statut :** conception retenue, implémentation progressive à partir du patch 061
**Périmètre :** digest pédagogique, export documentaire, thèmes et templates Typst
**Hors périmètre :** gestion académique (tâches, devoirs, évaluations et notes), reportée à une branche ultérieure.

## 1. Principes non négociables

1. Le digest approuvé est la source de vérité de l'export. Le générateur ne complète pas les connaissances par un nouvel appel IA.
2. Chaque élément conserve son contenu canonique, ses références de provenance, son état de revue et ses liens vers les topics approuvés.
3. L'importance pédagogique et les finalités sont des métadonnées explicites du digest, pas des déductions de la mise en page.
4. La sélection des éléments, le niveau de détail et la présentation visuelle sont trois axes indépendants.
5. Les digests v1 demeurent lisibles. Les nouvelles générations utilisent le contrat v2.
6. Les éléments proposés par un fournisseur restent en attente de revue ; seul le workflow de revue humaine peut les approuver.

## 2. Digest v2

### 2.1 Types d'éléments

Digest v2 conserve tous les types v1 et ajoute :

- `essential_point` : notion ou point essentiel formulé comme élément autonome ;
- `comprehension_question` : question visant à vérifier la compréhension d'une notion ;
- `application` : usage pratique explicitement relié à une notion ;
- `key_command` : commande, syntaxe ou instruction dont la forme exacte doit être conservée ;
- `comparison` : distinction structurée entre concepts proches ;
- `exam_guidance` : attente ou méthode de réponse pour une évaluation, si les sources l'étayent ;
- `revision_checklist` : liste de contrôle des connaissances à réviser.

Il ne faut pas remplacer un type précis par `summary` simplement parce que la donnée doit apparaître dans un résumé PDF. La catégorie sémantique décrit la donnée, pas son style visuel.

### 2.2 Finalités pédagogiques

Chaque élément v2 déclare une ou plusieurs finalités :

| Valeur | Sens |
|---|---|
| `memorize` | Mémoriser une information ou une formulation fiable |
| `understand` | Comprendre un concept, une relation ou un raisonnement |
| `apply` | Utiliser la notion dans une situation ou une procédure |
| `revise` | Réactiver les connaissances et vérifier qu'elles sont acquises |
| `prepare_exam` | Préparer une réponse, un raisonnement ou une résolution d'évaluation |

Ces finalités peuvent coexister sur un élément. Elles guident les profils d'export, sans constituer à elles seules un jugement de qualité.

### 2.3 Importance

Chaque élément v2 porte une importance :

- `essential` : caractère fondamental soutenu par des éléments réels du cours (emphase explicite, rôle de prérequis, répétition ou position structurante) ;
- `important` : connaissance importante dans le périmètre du cours ;
- `supplementary` : approfondissement ou complément utile.

Le fournisseur doit éviter de qualifier arbitrairement chaque définition d'essentielle. L'incertitude est préférable à une hiérarchie inventée ; la revue humaine conserve le dernier mot.

### 2.4 Contenu canonique et représentations

`content` demeure la représentation canonique. `presentation.compact` et `presentation.detailed` sont facultatives :

- `compact` formule l'essentiel en peu de mots, sans supprimer une condition, réserve ou étape nécessaire ;
- `detailed` explicite davantage le raisonnement, les conditions et les relations présentes dans les sources ;
- `null` signifie qu'aucune variante fidèle n'a pu être produite.

Le niveau demandé à l'export choisit une représentation par élément :

| `--detail-level` | Choix |
|---|---|
| `compact` | Variante compacte si disponible, sinon canonique |
| `standard` | Contenu canonique |
| `detailed` | Variante développée si disponible, sinon canonique |

Ce niveau ne sélectionne et n'exclut aucune catégorie. Il n'affecte jamais la clé d'une commande, le LaTeX exact, la réponse correcte, les données d'un exercice ou les choix d'une question. Pour les objets structurés, seules les explications peuvent être reformulées ; les données opératoires restent exactes.

## 3. Sélection des contenus PDF

### 3.1 Profils pédagogiques

Profils initiaux :

- `essential` : éléments explicitement essentiels et contenus nécessaires à leur compréhension ;
- `understanding` : définitions, concepts, explications, formules, comparaisons et questions de compréhension ;
- `practice` : applications, commandes, procédures, exemples et exercices ;
- `exam` : éléments `prepare_exam`, emphases du professeur, questions et méthodes de réponse étayées ;
- `complete` : tous les types exportables approuvés, sous réserve de provenance et de validité.

Les règles exactes de sélection seront versionnées et testées. Un profil ne doit pas présumer la présence d'un type : il est calculé à partir des éléments du digest et affiche les absences.

### 3.2 Filtres explicites

`--include kind1,kind2` et `--exclude kind1,kind2` sont mutuellement exclusifs.

- `--include` remplace le choix initial du profil par la liste explicite des catégories.
- `--exclude` part du profil choisi (ou du profil par défaut) et retire les catégories indiquées.
- Sans profil ni filtre, Nemo utilise le profil `understanding` par défaut. Le catalogue est toujours calculé à partir des seuls éléments approuvés.
- `--list-elements` affiche le catalogue dynamique présent dans le digest approuvé.
- Type inconnu, doublon ou type absent du digest : message explicite ; aucune catégorie inconnue n'est ignorée silencieusement.
- L'export est bloqué si aucune donnée ne reste après sélection.

### 3.3 CLI cible

```bash
nemo build SESSION --format pdf --list-elements
nemo build SESSION --format pdf --profile essential --detail-level compact
nemo build SESSION --format pdf --profile exam --detail-level detailed --theme academic
nemo build SESSION --format pdf --include definition,formula,example
nemo build SESSION --format pdf --profile complete --exclude flashcard_draft,uncertainty
nemo pdf theme list
nemo pdf theme init my-theme
nemo pdf theme validate my-theme
```

`--include` et `--exclude` ne peuvent pas être employés ensemble. Le profil, la liste retenue et le niveau de détail sont consignés dans le manifeste de génération.

`nemo build --format pdf --list-elements` affiche le catalogue et la sélection. `nemo build --format pdf [--output support.pdf] [--theme academic]` compile le document ; sans sortie explicite, le fichier `nemo-<référence-courte-de-séance>.pdf` est créé dans le répertoire courant. `nemo build --format typst --output support.typ [--theme-file theme.toml]` continue d'écrire uniquement la source.

## 4. Thèmes et templates Typst

La personnalisation comporte deux couches.

### 4.1 Thème TOML (personnalisation sans programmation)

Le thème cible configure les dimensions de page, marges, typographies, tailles, espacements, couleurs, en-têtes, pieds de page, colonnes et disposition par type de contenu. Il ne contient ni code ni exécution de commande. Le schéma implémenté au patch 064 couvre page/taille/orientation/marges, typographie, couleurs, colonnes et dispositions ; les en-têtes/pieds de page sont reportés.

Exemple indicatif :

```toml
[theme]
name = "academic"
version = 1

[page]
size = "a4"
orientation = "portrait"
margin_top = "20mm"
margin_bottom = "18mm"
margin_left = "17mm"
margin_right = "17mm"

[typography]
body_font = "Libertinus Serif"
heading_font = "Libertinus Sans"
body_size = "10.5pt"
heading_size = "16pt"
line_spacing = 1.25
paragraph_spacing = "5pt"

[elements.definition]
layout = "card"
columns = 2
spacing = "8pt"

[elements.formula]
layout = "formula_block"
columns = 1

[elements.key_command]
layout = "code_block"
columns = 1
```

Les noms de police sont résolus localement. Une police indisponible provoque un avertissement ou une erreur selon le mode strict choisi ; Nemo ne télécharge pas implicitement de police.

### 4.2 Contrat de template avancé

Un template Typst est un petit programme de composition. Il ne lit ni SQLite, ni le vault, ni les structures Rust internes. Au patch 065, Nemo lui fournira trois modules Typst stabilisés :

- `document_data.typ` : données documentaires normalisées et déjà filtrées ;
- `theme_data.typ` : thème TOML validé, rendu sous forme de valeurs Typst ;
- `nemo_kit.typ` : bibliothèque de composants documentaires fournie par Nemo.

Le template utilisateur exporte une fonction `render(doc, theme, kit)` qui retourne le contenu Typst final. Les fonctions du kit sont des valeurs de dictionnaire Typst et s'appellent avec une expression parenthésée :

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

Le modèle normalisé `doc` expose des champs stables et documentés :

- `metadata` : titre, cours, séance, date, référence du digest et révision approuvée ;
- `sections` : sections ordonnées, avec `category`, `title` et `items` ;
- chaque élément : `id`, `category`, `content` sélectionné selon `--detail-level`, `canonical_content`, `latex`, `explanation`, `purposes`, `importance`, `topic_ids` et `evidence` ;
- chaque preuve : identifiant/titre de ressource, page ou intervalle temporel, extrait si disponible.

Le kit fournira des composants stables : `title_page`, `table_of_contents`, `section_heading`, `render_item`, `definition_card`, `essential_note`, `formula_block`, `example_block`, `exercise_block`, `question_block`, `command_block`, `glossary_table` et `source_reference`. `render_item` sélectionne le composant par défaut à partir du type ; le template peut composer ces composants autrement ou écrire son propre Typst.

Le template intervient après la sélection et la normalisation : les éléments exclus ne sont pas présents dans `doc`. Il peut changer l'ordre et la disposition du PDF, mais le modèle canonique et les preuves transmis à l'export restent inchangés.

### 4.3 Sécurité et portabilité

Un template `.typ` est du code fourni par l'utilisateur et doit être traité comme tel. Le build est exécuté sans shell, avec une racine Typst limitée à un répertoire de staging qui contient le template, le kit et les assets autorisés. Les imports de packages `@namespace/name` sont refusés ; les assets sont bornés, sans liens symboliques, fichiers Typst ni WebAssembly. Le compileur est arrêté après un délai maximal. Le binaire Typst doit être installé séparément et accessible dans `PATH`.

Arborescence cible :

```text
~/.config/nemo/pdf/themes/
  default/
    theme.toml
    template.typ
  academic/
    theme.toml
    template.typ
    assets/
      logo.png
```

`nemo pdf theme init NAME` copie un thème de départ ; `validate` contrôle le TOML, le contrat de fonction et compile un document fixture. Le thème livré par Nemo n'est pas modifié lors des mises à jour.

## 5. Architecture de l'export

Le crate `nemo-export` reçoit un `ApprovedDigestDocument` déjà assemblé par `nemo-app`. Il ne connaît pas les repositories et ne fait pas de sélection SQL.

Pipeline :

1. charger une révision approuvée et immuable du digest ;
2. construire le catalogue dynamique ;
3. résoudre profil/include/exclude et valider la sélection ;
4. sélectionner la variante selon `detail-level` ;
5. construire le modèle documentaire normalisé avec provenance ;
6. rendre Markdown ou Typst ;
7. compiler Typst en fichier temporaire ;
8. valider le PDF et publier sans écraser un export existant ;
9. écrire un manifeste sidecar JSON (`<pdf>.manifest.json`) avec digest/run/révision, filtre, profil, détail, thème/template, version Typst, assets et empreintes.

L'export n'appelle pas le fournisseur LLM. La génération IA du digest et l'export déterministe sont deux opérations différentes.

## 6. Historique Git et gestion académique

Les commandes Nemo de haut niveau (`nemo history status|checkpoint|log|diff|sync|restore`) et le passthrough `nemo history -- <git-args...>` sont implémentés. Les commandes de lecture fournissent des données JSON dédiées ; le passthrough transmet les arguments après `--` directement au binaire Git, depuis la racine du vault, sans shell, et relaie stdout, stderr ainsi que le code de sortie.

Les checkpoints ajoutent uniquement des fichiers texte sous une allowlist de chemins versionnables (configuration non secrète, prompts/schémas/glossaire, notes Markdown adoptées et manifestes). Ils refusent les changements déjà indexés, ignorent les fichiers binaires et la base `.nemo`, puis présentent les fichiers retenus/exclus avant confirmation. La synchronisation rafraîchit l'upstream configuré et montre la destination ainsi que les commits avant le push. La restauration Git ne modifie jamais le vault : elle copie un artefact texte autorisé vers une nouvelle destination extérieure, sans écrasement. Les options non interactives exigent `--yes` pour confirmer un commit ou un push.

La gestion académique (tâches, devoirs, TP, projets, échéances, examens, notes, évaluations et tableau de bord) est explicitement reportée à une branche fonctionnelle ultérieure. Elle n'est pas un prérequis à l'achèvement des travaux généraux de sauvegarde, export, historique et révision.

## 7. Plan de clôture révisé — 18 novembre 2026

Les patches 061–066 livrent le modèle Digest v2, la sélection d'export, le rendu et la compilation PDF, les thèmes/templates, le manifeste et les titres de provenance. Le manifeste et le parcours de compilation ont passé les tests automatisés et une compilation Typst réelle ; l'acceptation visuelle est regroupée avec les essais manuels.

1. **Clôturer l'export PDF (patch 066)** : compléter les contrôles automatisés d'intégrité et de publication du PDF ; conserver l'inspection visuelle pour l'étape 5.
2. **Historique Git (patchs 067–068)** : commandes de consultation, checkpoint, sync et restauration ainsi que le passthrough sont implémentés et couverts par des tests locaux ; le contrôle des parcours réels reste inclus dans l'étape 5.
3. **E2E et documentation (patch 069)** : livré un parcours CLI réel import→recherche→revue/quiz→backup/restore et le guide [E2E_VALIDATION.md](./E2E_VALIDATION.md). Les intégrations HTTP du quiz web restent couvertes par les tests du patch 055 ; les périphériques, fournisseurs externes et supports réels relèvent de l'étape 5.
4. **Durcissement transversal (patchs 070–071 livrés)** : resolver keyring/Secret Service avec repli environnement, saisie masquée des secrets, affichage de l'espace libre et prévalidation des écritures estimables ; poursuivre les frontières de sécurité et les cas de récupération, puis vérifier le coffre réel à l'étape 5.
4 bis. **Sorties CLI humaines (patch 072 en cours)** : garder `--json` comme contrat machine et rendre les sorties humaines pretty par défaut, cohérentes entre commandes, avec couleurs accessibles, tableaux lisibles, emphases et indicateurs de progression adaptés au terminal. Le patch 072 harmonise le rendu générique et plusieurs vues dédiées (diagnostic, sauvegardes, périphériques audio, quiz, revue et questions), en plus de l'ouverture explicite des fichiers exportés ; il reste à terminer les vues spécialisées et à valider le parcours sur le terminal cible.
5. **Acceptation utilisateur et corrections** : après les étapes 1–4 bis, tester sur la machine cible (microphone, ASR, PDF/OCR, quiz iPhone, sauvegarde/restauration), consigner les défauts observés et les corriger.
6. **Finition** : formatage Rust global, vérification complète sans mode de report, revue de la documentation et rapport final.

FSRS reste conditionnel à la validation du modèle d'événements et de notation. La gestion académique (devoirs, TP, projets, échéances, examens, notes et tableau de bord) reste reportée à une branche ultérieure et ne bloque pas la clôture générale.

La gestion académique reste reportée.
