# Moteur déterministe de quiz

Le crate `nemo-quiz` porte la sélection et la correction pures. Il ne dépend
pas de SQLite, du CLI, du réseau ou d'un fournisseur IA. Les couches
applicatives lui transmettent les questions disponibles, leur version active
approuvée et un instantané agrégé de l'historique.

## Conditions d'éligibilité

Une question ne rejoint le pool que si :

- elle appartient exactement au cours demandé ;
- son état global est `active` ;
- le pointeur `active_version_id` désigne précisément la version fournie ;
- cette version appartient à la question et son état est `approved` ;
- le payload de la version passe à nouveau la validation métier ;
- au moins un thème correspond au filtre demandé, si un filtre existe ;
- le délai minimal depuis la dernière réponse est écoulé. Les dates de création et d’approbation de la version doivent être cohérentes avec l’instant de sélection.

Les questions hors périmètre, inactives, sans version active approuvée, hors
thèmes et trop récemment posées sont exclues avec une raison structurée. Un
pool dupliqué ou une version approuvée invalide est une erreur d'intégrité, pas
une exclusion silencieuse.

## Priorité et diversité

L'algorithme n'utilise aucun axe de difficulté. Il calcule un ordre reproductible
à partir de l'historique fourni :

1. faiblesse observée sur les thèmes couverts (signal le plus important) ;
2. taux d'erreur propre à la question ;
3. ancienneté de la dernière réponse ;
4. bonus modéré pour les questions jamais vues.

Le score initial est calculé en points entiers : `faiblesse_thèmes × 10 +
faiblesse_question × 5 + jours_depuis_dernière_réponse_cappés_à_365 × 50 +
bonus_jamais_vue (10 000)`. Les faiblesses sont des taux d'erreur en points de
base (0–10 000). Le choix est glouton : après chaque question sélectionnée, une
pénalité de répétition de 20 000 points par fréquence moyenne de thème déjà
couvert est appliquée. Quand un filtre de thèmes explicite est fourni, seuls
ces thèmes participent à la priorité et à la pénalité de diversité. Les égalités
sont départagées par identifiant stable. À entrées et date de référence
identiques, l'ordre est identique même si le pool arrive dans un ordre différent.

Le plan conserve l'instant de sélection, le nombre demandé, l'intervalle
anti-répétition, le pool candidat, l'ordre, les versions exactes, la couverture
par thème, les exclusions et une justification structurée par question. Les
filtres acceptent au plus 64 thèmes et les plans sont revalidés avant toute
proposition assistée ou correction : intégrité du manifeste, unicité des
questions/versions, versions non nulles, contenu et couverture thématique sont
contrôlés. La méthode `validate_proposed_order` permet à une future composition
assistée de vérifier que chaque identifiant appartient au pool autorisé et
n'est pas répété ; l'assistance ne peut pas élargir le périmètre.

## Correction

`grade_quiz` corrige depuis les payloads immuables inclus dans le plan :

- `single_choice` et `true_false` : une seule option au maximum ;
- `multi_select` : ensemble exact des options attendues, sans crédit partiel ;
- une sélection vide est enregistrée comme une question passée et compte faux ;
- chaque réponse doit viser la version exacte du plan ;
- les options inconnues, répétées, plusieurs réponses à une question ou les
  réponses manquantes sont rejetées.

Le résultat contient chaque réponse corrigée, la clé, l'explication, le temps
par réponse, le nombre de bonnes réponses, le total, le temps total et un score
entier en points de base (0–10 000). Aucun LLM ne participe à la correction.

## Persistance des tentatives (patch 045)

`QuizRepository` relie désormais le moteur pur à SQLite sans déplacer les
règles métier dans l'adaptateur. La migration `0008_quiz_attempt_persistence.sql`
complète les tables de base :

- un plan est enregistré avec son manifeste candidat, son ordre et les IDs UUID
  des versions exactes retenues ; il est immuable ;
- une session référence un plan enregistré et conserve son état (`in_progress`,
  `completed`, `abandoned`), ses dates et son résultat ;
- chaque réponse conserve les options choisies, la version UUID exacte, la
  correction déterministe, le temps passé et l'horodatage ; les réponses sont
  immuables ;
- les tentatives terminées alimentent un instantané par question-version et par
  thème. Les sessions abandonnées ou incomplètes n'entrent pas dans les scores ;
- les réponses héritées des anciennes sessions terminées sont rattachées à la
  version correspondante quand elle existe encore, afin de préserver leurs
  statistiques ; les anciennes sessions non terminées deviennent abandonnées
  et ne peuvent pas être reprises sans plan figé.

La création d'un plan/session et la finalisation sont transactionnelles et
rejouables avec le même identifiant. Une réponse identique répétée retourne la
même correction ; une réponse différente à une question déjà répondue est
refusée. Un nouveau démarrage revalide que les questions sont encore actives,
que leurs versions figées restent approuvées et qu'aucun signalement n'est en
attente. Une session déjà commencée continue en revanche avec son snapshot même
si la question est révisée ensuite. La finalisation exige exactement une réponse
par question ; une session abandonnée n'est jamais comptée dans les performances.

## Parcours applicatif et CLI (patch 052)

- `nemo quiz --course REF --topic notion --count 5` résout le cours et les notions,
  charge les versions actives approuvées, applique l'historique puis persiste un
  plan immuable et une session avant de demander les réponses.
- Les choix sont entrés par clé ; une multi-sélection accepte des clés séparées
  par des virgules et une ligne vide enregistre une question passée. La correction
  reste déterministe et locale.
- `nemo quiz resume REF`, `nemo quiz show REF`, `nemo quiz abandon REF` et `nemo quiz sessions` permettent
  de reprendre ou consulter les tentatives persistées.
- `nemo stats --course REF --topic notion` calcule les taux par question et par notion depuis
  les seules sessions terminées ; le filtre `--topic` est répétable ; `--sessions` ajoute la liste des sessions.
- `nemo quiz export-anki --course REF --output cartes.tsv` exporte les questions
  actives dont la version est approuvée. Le TSV utilise les champs recto, verso,
  tags, n'écrase jamais un fichier existant et échappe tabulations/retours ligne.
- Pour les scripts et tests de bout en bout, `--answer KEY` répétable fournit
  une réponse par question ; `--json` retourne le plan/session/résultat structuré.

Le mode assisté et le serveur web restent hors de ce patch : le premier doit
utiliser un pool candidat déterministe strictement borné et le second sera
introduit en phase 6 avec Axum, token à TTL et option LAN explicite.
