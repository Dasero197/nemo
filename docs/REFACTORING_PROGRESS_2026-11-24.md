# État courant — 26 novembre 2026 : sortie terminale unifiée

Le binaire CLI dispose désormais d'un unique point de sortie (`cli::output`). Les
macros `nemo_print!`, `nemo_println!`, `nemo_eprint!` et `nemo_eprintln!` ne font
qu'appeler cette façade ; elles ne réalisent aucun rendu. Les commandes qui ont une vue
structurée construisent un `PresentationModel`, puis le transmettent à la façade `cli::output`.
Les messages courts, prompts, erreurs Clap, découvertes et flux externes capturés utilisent
également cette façade ; elle seule instancie le `PrettyRenderer` ou le `JsonRenderer`. Le JSON est volontairement breaking :
l'enveloppe unique expose `title`, `badge`, `sections` et `data` lorsqu'elle existe.

L'ancien `nemo-cli/src/pretty.rs` a été supprimé et remplacé par `presentation.rs`, qui ne
construit que des `PresentationModel` ; il ne contient aucun renderer. PrettyRenderer et
JsonRenderer ne sont instanciés que par `cli::output`. La découverte CLI construit elle aussi
un `PresentationTree` et utilise le même modèle en Pretty comme en JSON. Les vues de sauvegarde,
d'historique, de documents et les suggestions après ingestion construisent des modèles complets
plutôt que des séquences de messages formatés. La couche JSON de compatibilité a été supprimée.

`scripts/check-cli-renderer.sh`, appelé par `scripts/verify.sh`, interdit les macros natives
d'écriture dans le workspace, les fonctions locales `print_*`, les accès aux flux hors des
adaptateurs autorisés et toute instanciation des renderers en dehors de `cli::output` (hors tests).

`nemo ingest record` construit ses panneaux et résumés avec des modèles structurés. Les
prompts et tableaux passent par le renderer partagé. Le temps actif est affiché dans le prompt
à chaque interaction ; aucun thread de progression ne réécrit la ligne de saisie pendant que
l'utilisateur tape. Les opérations de démarrage, pause, reprise et arrêt passent par le runner
d'événements commun.

Les journaux techniques restent séparés : INFO est conservé dans le fichier rotatif par
défaut, WARN/ERROR restent visibles, `--info` et `--debug` activent explicitement leur
affichage terminal, et `--json` réserve stdout au modèle JSON et stderr à la progression
NDJSON.

---

# État courant — 26 novembre 2026

Cette section décrit l'état le plus récent et prévaut sur les notes historiques des
incréments qui suivent ce titre. Le renderer CLI commun est maintenant le point de sortie
unique : `nemo-cli/src/cli/output.rs` rend les `PresentationModel` avec les renderers de
`nemo-core`; les macros natives de sortie sont bannies par `scripts/check-cli-renderer.sh`.
Le contrat `--json` utilise uniquement l'enveloppe structurée `PresentationModel` et ne
conserve aucun chemin de compatibilité. Les aides Clap, erreurs, prompts, sorties Git
capturées, vues de tableaux et états de `ingest record` sont également raccordés à cette
façade. `ingest record` conserve uniquement les entrées interactives comme contrôle TTY ;
son affichage d'état et sa progression passent par le renderer commun.

Le subscriber `tracing` est séparé du contenu métier : INFO/DEBUG vont au fichier rotatif
par défaut, et ne sont affichés sur stderr que si `--info`/`--debug` est explicitement
sélectionné (jamais dans le canal d'un mode JSON). Les événements d'opération portent les
identifiants de corrélation connus (`operation_id`, `run_id`, `ai_operation_id`).

La validation de ce dernier lot doit être effectuée sur la machine de développement avec
`NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` ; l'environnement de préparation ne dispose pas
de Cargo. Aucun commit n'est créé et le formatage reste différé.

---

# Refactorisation structurelle Nemo — 24 novembre 2026

## Portée de ce patch

Ce patch applique les extractions structurelles qui peuvent être réalisées sans
changer les contrats métier ni les données persistées. Il ne prétend pas terminer
les phases fonctionnelles 5 à 10 du plan général.

## État par phase

| Phase | État dans le snapshot remis | Changements de ce patch |
|---|---|---|
| 1. `nemo-app` | Le service applicatif était déjà réparti en modules de domaine (`academic`, `audio`, `digest_*`, `questions`, `topics`, `quiz`, etc.). | Préservation de cette organisation. Extraction complémentaire de `backup.rs` en `backup/create.rs`, `backup/listing.rs`, `backup/restore.rs` ; les types, erreurs et helpers communs restent dans la façade. |
| 2. `nemo-cli` | Des fichiers `commands`, `configuration`, `handlers` et `interactions` existaient déjà, mais le point d'entrée principal portait encore l'application CLI. | `main.rs` devient un point d'entrée mince ; un module `cli` raccorde commandes, configuration, handlers, interactions, support transversal et dispatch. Le dispatch reste volontairement à découper davantage : il contient encore l'orchestration complète. |
| 3. `nemo-store` | `sqlite.rs` regroupait la connexion, les migrations, les helpers et les implémentations des ports. | Extraction des repositories par responsabilité : `academic`, `context`, `materials`, `topics`, `questions`, `quiz`, `review_iterations`, `processing_jobs`, `search`. La façade conserve connexion, migrations et helpers partagés ; les tests sont déplacés dans `sqlite/tests.rs`. |
| 4. Autres crates | Plusieurs crates étaient déjà partiellement modulaires (`nemo-llm`, `nemo-export`, `nemo-web`). | Découpage supplémentaire de `nemo-domain` (`entities/{academic,materials,processing_state,topics,questions}.rs`), `nemo-quiz` (`quiz/{selection,grading,error}.rs`), de l'adaptateur FFmpeg (`nemo-media/src/ffmpeg.rs`) et de la sauvegarde applicative. `nemo-llm/providers.rs`, `nemo-web/src/lib.rs`, `nemo-export/src/lib.rs` et certains modules applicatifs restent à examiner. |
| 5. Contrats applicatifs | `ApplicationResult`, entrées typées, événements et actions utilisateur présents. | Incrément courant : contrats raccordés pour le cycle académique/contexte, ressources, Topics, Questions, Quiz, revue Digest/itérations, recherche, ingestion, extraction PDF, audio, transcription, jobs, diagnostics, opérations IA, planning/reprise Digest, exports Anki/PDF et corrections de transcription. Les opérations runtime de capture gardent un handle local (`ActiveAudioCapture`) et les flux GUI/Web génériques restent à finaliser. |
| 6. Présentation | Modèles structurés et renderers Pretty/JSON présents dans `nemo-core`. | Le chemin générique `emit()` construit un `PresentationModel` et appelle `PrettyRenderer` ou `JsonRenderer`. Le JSON est désormais l'enveloppe structurée unique (`title`, `badge`, `sections`, `data`) ; aucune compatibilité avec les payloads historiques n'est conservée. La façade `cli::output` centralise aussi les messages textuels, les prompts, les vues spécialisées et les événements de progression ; un contrôle dans `verify.sh` interdit les macros natives d'écriture terminal. |
| 7. Journalisation | Subscriber CLI, spans de corrélation et masquage présents. | Les opérations enveloppées utilisent un span avec `operation_id`/`run_id`, les événements de progression sont masqués avant log et diffusion. La couverture des méthodes métier synchrones et de l'adaptateur Web n'est pas encore uniforme. |
| 8. Moteur commun IA | `ai_operations.rs` fournit déjà une persistance partielle des opérations et résultats intermédiaires. | Pas de migration des Digest/Topics/Questions/Suggestions dans ce patch. Les transitions, reprises et corrections versionnées requièrent des tests métier dédiés. |
| 9. Runs et accumulation | Les runs et une partie de leur historique sont persistés. | Pas de changement de modèle de données ni d'agrégation multi-runs. À traiter après stabilisation du moteur commun. |
| 10. Finalisation fonctionnelle | Fonctionnalités CLI existantes, couverture et cohérence variables selon commandes. | Aucun changement fonctionnel volontaire ; ce patch vise les frontières de modules. |
| 11. Documentation et validation | Documentation existante. | Ajout de ce relevé d'état. Vérification Rust complète non exécutable dans l'environnement de préparation si Cargo/rustfmt/Clippy sont absents ; la commande canonique est fournie dans la réponse. |

## Audit du snapshot du 25 novembre 2026 — raccordement des adaptateurs

L'archive remise pour l'audit ne contient pas de métadonnées `.git`. Les constats
ci-dessous portent donc sur le code présent dans l'archive et les patchs préparés sur
cette base ; ils ne prétendent pas comparer les modifications locales non exportées.

La revue a confirmé que plusieurs contrats existaient sans être utilisés sur le chemin
réel d'exécution. L'incrément 5.5 raccorde les opérations suivantes :

- Quiz CLI et Web : démarrage, consultation, réponse, terminaison et abandon utilisent
  les mêmes entrées typées `nemo-app`.
- Revue : démarrage des revues Topics, Questions et Digest ; lecture de l'itération
  courante et de son historique ; choix, réponse, correction, choix groupé, réouverture,
  suspension, reprise, confirmation et annulation utilisent les cas d'usage typés.
- Taxonomie : création, renommage, fusion, relation et association/désassociation des
  topics dans la CLI utilisent les wrappers typés.
- Ressources : liaison, retrait de liaison et suppression dans la CLI utilisent les
  wrappers typés ; la liste des séances de `doc list` passe par `ListSessionsInput`.

Les méthodes historiques restent l'implémentation déléguée pour préserver les invariants
métier. Les handlers de production du serveur Web n'appellent plus directement les
méthodes legacy du quiz ; les appels restants dans `nemo-web/src/lib.rs` appartiennent
aux tests.

### Points encore ouverts après cet audit

- Des lectures CLI n'ont pas encore d'entrée typée ou n'utilisent pas encore leur contrat :
  notamment les relations de topics, la consultation/détail des questions et certaines
  lectures de ressources. Les lister précisément avant de clore la phase 5.
- `run_with_events` dispose du pont vers `OperationEvent`, mais l'audit statique du
  snapshot ne trouve pas encore d'appel de production : les traitements longs doivent
  être raccordés à une interface d'événements sans perdre les callbacks/progressions
  historiques.
- Les types `InteractionRequest` et `OperationAction` sont validés unitairement, mais
  aucune boucle générique request/response ne relie encore une interface hôte à une
  opération persistée. Ne pas présenter ce contrat comme un workflow interactif terminé.
- Le renderer commun de `nemo-core` et `emit_presentation` sont présents, mais aucun
  chemin de commande métier observé n'utilise `emit_presentation`. La phase 6 exige un
  raccordement réel et des tests de parité JSON/Pretty ; la présence des types ne suffit pas.
- La modularisation est incomplète au regard de la cible indicative : les modules
  `dispatch.rs`, `service/mod.rs`, `providers.rs` et `nemo-web/src/lib.rs` restent
  volumineux et demandent des extractions orientées responsabilité.

Cet incrément est un audit statique et une modification de câblage. La validation de
compilation/Clippy/tests reste celle du poste Fedora, par `NEMO_SKIP_FORMAT=1
./scripts/verify.sh` ; l'environnement de préparation ne dispose pas de Cargo.

## Invariants conservés intentionnellement

- Aucun changement de schéma SQL, de migration, de contrainte ou de transaction.
- Les blocs d'implémentation des repositories SQLite sont déplacés sans réécrire
  leurs requêtes ni leurs transactions.
- Les types publics des crates `nemo-domain` et `nemo-quiz` restent réexportés
  depuis leurs façades historiques.
- Les fonctions de sauvegarde restent accessibles par les mêmes chemins crate.
- Les tests unitaires sont déplacés avec leur module parent et non supprimés.
- Pas de formatage automatique, de modification de `Cargo.lock` ni de commit.

## Étapes restantes recommandées

1. Exécuter le contrôle complet sur une machine munie de Rust stable, rustfmt et
   Clippy ; corriger les erreurs de compilation avant toute nouvelle extraction.
2. Terminer la séparation interne de `nemo-cli` (dispatch par groupes de commandes
   et configuration par domaine), sans déplacer de logique métier dans les handlers.
3. Examiner `nemo-llm/providers.rs`, `nemo-web/src/lib.rs`, `nemo-export/src/lib.rs`
   et les helpers encore présents dans `nemo-app/src/service/mod.rs`.
4. Intégrer progressivement les contrats d'opération et les renderers communs,
   chacun dans un patch comportemental dédié avec tests de parité.
5. Concevoir le moteur d'opérations IA et l'accumulation multi-runs avec migrations
   additives et tests de reprise/historique avant de migrer les cas d'usage existants.


## Incrément 5.2 — Cas d'usage académiques en lecture

Cet incrément étend le contrat commun aux listes des années académiques et des séances.
Les entrées `ListYearsInput` et `ListSessionsInput` sont strictes à la désérialisation
(`deny_unknown_fields`). La liste des séances conserve exactement les règles de l'API
historique : référence explicite de cours si fournie, sinon cours du contexte actif,
avec le comportement historique lorsque le contexte ne contient pas de cours.

La CLI appelle désormais les cas d'usage typés pour `year list` et `session list`, puis
transmet uniquement `ApplicationResult.data` au renderer existant. Cela maintient la
parité Pretty/JSON en attendant la phase 6. Des tests vérifient l'équivalence entre les
résultats typés et les méthodes historiques, et le rejet des champs d'entrée inconnus.
Aucune migration de stockage ni modification métier n'est introduite.


## Incrément 5.3 — Consultations typées des domaines IA et quiz

Les entrées `ListTopicsInput`, `ListTopicSuggestionsInput`, `ListQuestionsInput` et
`ListQuizSessionsInput` encadrent les consultations des notions, suggestions, questions
et sessions de quiz. `LoadDigestReviewInput` et `DiffDigestRunsInput` encadrent la lecture
et la comparaison des revues Digest. Les méthodes historiques restent disponibles ; les
nouveaux cas d'usage les délèguent sans changer leur résolution de contexte, leurs filtres,
leurs limites ou leurs règles métier.

Les chemins CLI `topics list`, `topics suggestions`, `questions list`, `quiz sessions`,
`review` en lecture et `runs diff` consomment désormais `ApplicationResult.data` et
conservent les renderers Pretty/JSON existants. Les tests ajoutent les allers-retours JSON
et le rejet des champs inconnus pour les entrées, ainsi que des contrôles de parité avec
les méthodes historiques pour les listes de topics, suggestions, questions et quiz.
Aucune opération IA longue ni mutation de revue n'est migrée dans cet incrément.


## Incrément 5.4 — Mutations typées des questions, suggestions et revues Digest

Les contrats `DecideTopicSuggestionInput`, `CreateQuestionDraftInput`,
`ReviseQuestionInput`, `ArchiveQuestionInput`, `ReviewDigestItemInput` et
`EditDigestItemInput` étendent la frontière applicative aux premières mutations.
Les décisions topic et Digest utilisent des énumérations explicites ; les payloads de
question restent les objets métier validés par `nemo-domain`. Les cas d'usage retournent
`ApplicationResult<T>` et délèguent aux opérations historiques, qui restent disponibles.

La CLI utilise désormais ces cas d'usage pour `topics accept|reject`, `questions new`,
`questions revise|archive` et `review approve|reject|edit`. Les contrôles interactifs
et les renderers ne changent pas : seule la frontière d'appel est remplacée. Les tests
couvrent les allers-retours de sérialisation, le rejet des champs inconnus et l'emploi
des nouveaux contrats dans le flux existant de création, révision et archivage d'une
question. Les mutations d'itération interactives, la génération IA et les opérations
longues restent à migrer dans des incréments dédiés.


## Incrément 5.5 — Raccordement des contrats aux adaptateurs

Les contrats de quiz existants sont maintenant utilisés par les parcours de production
CLI et Web pour démarrer, lire, répondre, terminer et abandonner une session. Les
méthodes legacy restent appelées par les tests d'intégration Web uniquement.

Le démarrage de la revue des questions dispose désormais de `StartQuestionReviewIterationInput`
et d'un wrapper applicatif. Les lectures de l'itération courante et de l'historique disposent
de contrats dédiés. Toutes les commandes `iter` et la boucle interactive CLI délèguent
les décisions, corrections, choix groupés, reprises, suspensions, confirmations et
annulations aux wrappers typés.

Les mutations de la taxonomie Topics (création, renommage, fusion, relations, associations
séance/ressource) et les mutations des ressources (liaison, retrait et suppression) sont
raccordées aux cas d'usage typés depuis la CLI. La commande `doc list` passe également
par la liste de séances typée. Les renderers et la présentation de sortie restent
inchangés dans cet incrément.

Les vérifications statiques de l'incrément ne remplacent pas la validation du workspace.
Après application, exécuter `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` sur la machine de
développement ; le formatage reste différé.


### Phase 5.6 — fermeture des chemins de lecture CLI

Entrées typées et façades `ApplicationResult` ajoutées pour `ShowSessionInput`,
`ListMaterialsInput`, `ShowMaterialInput`, `ListTopicRelationsInput`,
`ShowQuestionInput` et `ListQuestionVersionsInput`. Les handlers CLI de consultation
ont été raccordés à ces façades, y compris les lectures secondaires dans les sorties
d'ingestion et de transcription. Les appels directs conservés dans les tests ne sont
pas des contournements de l'adaptateur de production.

**Contrôles statiques de ce snapshot :** aucun appel direct aux anciennes méthodes
`list_topic_relations`, `show_question`, `list_question_versions`, `list_materials`,
`show_material` ou `show_session` dans les handlers CLI de production. Compilation,
Clippy et tests restent à confirmer avec `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` sur
la copie locale la plus récente.

### Audit complémentaire — sécurité du moteur d'opérations IA

Le stockage des opérations IA valide désormais les identifiants UUID avant de construire
un chemin, refuse les répertoires/manifests symboliques et limite la lecture des artefacts
aux chemins relatifs `operations/...` du vault. Les composants de chemin sont inspectés
un par un ; les chemins absolus, traversals (`..`) et liens symboliques sont rejetés.
Les écritures JSON d'état passent par un fichier temporaire synchronisé puis renommé,
afin de ne pas tronquer le manifeste lors d'une interruption pendant l'écriture.
Des tests couvrent les identifiants traversants, les chemins d'artefacts hors vault et
les liens symboliques (sur Unix).

### Écarts qui restent ouverts après audit du snapshot du 25 novembre

- **Phase 4 :** les frontières de crates sont meilleures, mais `nemo-cli/src/cli/dispatch.rs`,
  `nemo-app/src/service/mod.rs`, `nemo-llm/src/providers.rs` et `nemo-web/src/lib.rs`
  restent de gros points de concentration. Leurs responsabilités doivent encore être
  extraites par domaine, sans simple découpage mécanique.
- **Phase 5 :** les parcours CLI/Web académiques, quiz, revue, topics/questions/ressources
  et leurs consultations/mutations utilisent désormais les contrats typés. Les événements
  communs sont raccordés à la CLI pour audio inspect/normalize/transcribe et Digest run.
  Restent les opérations longues d'extraction/import, préparation Digest, génération
  Topics/Questions et export, le streaming Web, la boucle de réponse aux interactions et
  les tests de parité inter-adaptateurs.
- **Phase 6 :** les modèles et renderers existent, mais `emit_presentation` n'est pas
  encore appelé par les commandes de production. Les renderers communs ne sont donc pas
  encore le chemin d'affichage effectif.
- **Phase 7 :** le subscriber CLI, la corrélation d'opérations et les helpers de masquage
  existent ; l'instrumentation uniforme des cas d'utilisation/services n'est pas réalisée.
- **Phase 8 :** Digest/Topics/Questions enregistrent les réponses brutes et des états/résultats
  intermédiaires. La reprise Map/Reduce reste pilotée par le pipeline Digest dédié ;
  `retry_ai_operation_locally` ne prétend pas revalider une unité Map/Reduce isolément.
  Le pont d'événements est maintenant utilisé par la CLI pour audio inspect/normalize/transcribe
  et Digest run ; il reste à le raccorder aux autres opérations IA et à l'adaptateur Web.
- **Phase 9 :** les runs sont conservés par traitement et les questions/suggestions portent
  une provenance de run. Attention : `remove_material` est une suppression définitive
  explicite qui supprime également les jobs/runs liés et leurs artefacts associés. Si la
  règle métier doit garantir l'historique même après suppression d'une ressource, il faudra
  concevoir une archive/soft-delete et une migration dédiée plutôt que masquer ce comportement.
- **Phase 10 :** les contrôles ergonomiques restants de `ingest record`, de parité directe/`iter`
  et des sorties audio/Digest/topics/questions demandent encore un audit fonctionnel CLI.
- **Phase 11 :** l'audit final des migrations/idempotence, la documentation réconciliée,
  les tests de limites et la propreté Git restent à terminer sur le dépôt local courant.

Ces constats sont basés sur l'archive fournie, qui ne contient pas les métadonnées Git.
La validation Cargo/Clippy/tests doit être exécutée sur le dépôt local après application.

### Incrément 5.7 — Cycle de vie académique et contexte typés

Les contrats `CreateYearInput`, `UseYearInput`, `ShowYearInput`, `RenameYearInput`,
`ArchiveYearInput`, `CreateCourseInput`, `ShowCourseInput`, `ShowCourseDetailsInput`,
`RenameCourseInput`,
`ArchiveCourseInput`, `CreateSessionInput`, `RenameSessionInput`, `ArchiveSessionInput`,
`UseReferenceInput`, `CurrentContextInput`, `ClearCurrentContextInput` et `TodayInput`
complètent la frontière applicative pour le cycle de vie académique et le contexte.
Ils délèguent aux méthodes historiques et retournent `ApplicationResult<T>` sans déplacer
les règles de résolution ou de persistance.

Les commandes CLI `year`, `course`, `session`, `context` et `today` utilisent maintenant
les cas d'usage typés pour les opérations de cycle de vie, la sélection du contexte et
les lectures de contexte. Les appels de sélection de référence utilisés après ingestion
et dans les parcours Digest/revue passent également par `UseReferenceInput`.
Un test de bout en bout applicatif couvre création, activation, consultation, renommage,
archivage et partage du même état entre les cas d'usage.

Aucune migration SQL ni modification métier n'est introduite. Les opérations longues
d'ingestion/audio/transcription/Digest et les commandes techniques d'export/backup restent
à traiter séparément avec les contrats d'événements et de progression, avant clôture
complète de la phase 5.

### Incrément 5.8 — Événements communs pour les opérations longues (premier raccordement)

Le pont `run_with_operation_events` crée maintenant un identifiant d'opération UUIDv7,
transmet `Started`, les événements de progression, puis `Completed` ou `Error`. Il
préserve l'`AppError` natif pour les adaptateurs locaux de confiance, tout en n'émettant
que son `ApplicationFailure` générique dans l'événement d'erreur. Le contrat existant
`run_with_events` conserve sa signature et son résultat `ApplicationResult<T>`.

La CLI utilise maintenant ce pont pour `audio inspect`, `audio normalize` et
`audio transcribe`, ainsi que pour `digest run`. Les callbacks historiques de progression
restent utilisés à l'intérieur des services ; le flux d'événements commun les enveloppe
sans modifier les traitements ni leur persistance. Le renderer de progression existant
continue d'alimenter stderr/NDJSON et le reporter spécialisé Digest conserve son spinner.

Des tests vérifient le cycle Started/Progress/Completed, la cohérence de l'identifiant
sur toute la séquence et la préservation de l'erreur native tout en masquant les chemins
internes dans l'événement `Error`.

**Limites restantes :** cette tranche ne crée pas encore de boucle de réponse aux
`InteractionRequest` et n'émet pas d'événement de rattachement lorsqu'un `ProcessingRun`
est créé après le démarrage. Le contrat accepte un `run_id` fourni par l'hôte, mais les
commandes audio/Digest actuelles ne le connaissent pas à l'avance. Le serveur Web ne
publie pas encore ces événements en SSE/WebSocket. La phase 5 ne sera close qu'après
le raccordement des autres opérations longues (préparation Digest, extraction/import,
questions/topics/export) et le test de parité entre adaptateurs.


## Incrément consolidé 5.9 — contrats des opérations restantes, progression et présentation commune

Cette tranche complète le câblage des cas d'usage qui étaient encore appelés directement
par la CLI : résolution explicite/contextuelle d'une séance, suppression/récupération de
capture, liste des runs Digest reprenables, inspection du plan, diagnostic d'un run,
adoption des notes approuvées, comparaison des formulations Topics/Questions, statistiques
Quiz, export Anki, catalogue et modèle d'export PDF, résolution/chargement/sauvegarde des
révisions de transcription. Les entrées utilisent `deny_unknown_fields` et les façades
retournent `ApplicationResult<T>`.

Les chemins d'exécution longs complémentaires sont enveloppés dans `OperationEvent` :
reconstruction de l'index FTS5 (progression par ressource) et récupération/import de capture.
Les progressions transmises et journalisées par `run_with_operation_events` passent par
`nemo_core::redact_secrets` avant diffusion ; l'erreur native reste disponible à l'adaptateur
local, tandis que l'événement d'échec conserve le message normalisé. Les tests couvrent la
non-divulgation d'un secret dans un événement de progression.

### Phase 6 — activation du chemin de présentation commun

Le helper `emit()` sérialise la valeur métier, ajoute les références courtes, construit un
`PresentationModel`, puis appelle `emit_presentation()`. En mode JSON, `JsonRenderer` expose
l'enveloppe structurée unique ; en mode terminal, `PrettyRenderer` affiche les sections.
Les vues spécialisées ont été migrées vers ces mêmes modèles. Les payloads JSON historiques
et les renderers locaux ont été supprimés, Nemo étant encore en développement sans contrat
externe à préserver.

### Limites conservées et vérifications à faire sur le dépôt local

- Pas de boucle universelle request/response pour `InteractionRequest`/`OperationAction` :
  les types sont disponibles, mais l'exécution interactive reste portée par les adaptateurs
  qui savent présenter des invites (notamment la CLI). Le futur adaptateur GUI/Web devra
  fournir un transport de réponse dédié plutôt que simuler un terminal.
- Le processus de capture audio interactive conserve son handle d'exécution en mémoire ;
  l'exposer à un serveur GUI/Web exige un registre de sessions de capture et une politique
  de reprise/expiration, non inclus dans ce patch.
- La génération Topics/Questions signale des étapes de début/fin ; les sous-étapes internes
  des providers ne sont pas toutes diffusées par le même callback. Ne pas annoncer un
  pourcentage détaillé là où le moteur ne le fournit pas.
- Les grosses unités `dispatch.rs`, `service/mod.rs`, `providers.rs` et `nemo-web/src/lib.rs`
  restent candidates à un découpage orienté responsabilités ; elles ne sont pas réduites
  mécaniquement dans ce patch.
- Le modèle historique de suppression définitive de ressource peut supprimer jobs/runs
  associés. La conservation absolue après suppression doit faire l'objet d'une décision
  produit et d'une migration additive (archivage/soft-delete) ; aucun historique n'est
  silencieusement modifié ici.
- Ce patch ne change pas le schéma SQL, `Cargo.lock`, ni les règles métier. Il ne lance
  aucun formatage. Compiler, exécuter Clippy, les tests workspace et la documentation avec
  `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh` sur l'environnement Fedora avant de clore la phase.

## Incrément groupé 5.10 — contrats restants, sauvegardes et opérations d'interface

Le raccordement applicatif est étendu aux opérations de consultation et d'export qui
restaient à la frontière CLI : comparaison Topic/Question, statistiques Quiz, cartes Anki,
plan et diagnostics Digest, liste des runs reprenables, adoption des notes, catalogue et
construction d'export PDF, lecture et sauvegarde de révisions de transcription, récupération
et suppression de staging audio, ainsi que résolution explicite d'une séance dans le
contexte courant.

Les opérations de sauvegarde ont maintenant des entrées strictes et des façades
`ApplicationResult<T>` : catalogue, création, vérification par référence, vérification par
chemin et prévalidation/restauration autonome. Les commandes `backup` et `restore` utilisent
ces contrats. Les créations, vérifications et restaurations publient aussi les événements
communs de début et de fin ; leurs fonctions historiques sont conservées comme implémentations
internes/compatibles. Le chemin d'export Typst passe désormais par le même cas d'usage que
l'export PDF.

Le pont d'opérations est aussi utilisé pour la reconstruction FTS5 et la récupération de
captures, avec progression par ressource lorsque le service sait la fournir. La progression
est masquée avant journalisation et diffusion. Les sorties JSON continuent d'utiliser le
payload de compatibilité du modèle, sans exposer le modèle de présentation interne.

Un test de service supplémentaire vérifie que les contrats de sauvegarde partagent le même
état persistant pour la création, la liste, la vérification par référence, la vérification par
chemin et la prévalidation d'une restauration. Les entrées sauvegarde ont aussi des tests de
rejet des propriétés inconnues et un test de round-trip pour les chemins.

**État réaliste après cet incrément :** la phase 5 est largement raccordée pour les parcours
CLI et pour les routes Web Quiz ; les contrôles locaux de handles audio restent des détails
d'adaptateur, et les workflows d'interaction demandent encore un canal de réponse explicite
pour le Web/GUI. Le pont d'événements reste synchrone et ne persiste pas les événements. La
phase 6 est activée pour toutes les commandes qui utilisent le helper générique `emit`, mais
les vues métier spécialisées doivent encore être harmonisées et testées pour la parité. La
phase 7 n'est pas clôturée : l'instrumentation métier globale et l'initialisation du subscriber
par tous les hôtes restent à traiter.

Aucune migration SQL, aucune modification de `Cargo.lock`, aucun formatage ni commit.

## Mise à jour du 26 novembre 2026 — corrélation et observabilité

- `OperationEvent` transporte désormais `operation_id`, `ai_operation_id` et `run_id` lorsqu'ils sont connus ; les champs optionnels absents sont omis en JSON.
- Les callbacks de progression des générations Topics/Questions exposent l'identifiant AI et l'identifiant de génération tout en conservant les méthodes historiques.
- Le cycle des ProcessingRun (création, progression, succès, échec, reprise, interruption, annulation) est instrumenté avec des champs structurés non sensibles.
- Les providers LLM ajoutent des spans de requête, fallback et retry ; aucune prompt, réponse brute ou valeur secrète n'est journalisée.
- La corrélation est relayée aux événements NDJSON CLI. Le rendu métier JSON reste séparé des logs `tracing`.
- Les tests de contrats vérifient la présence des identifiants corrélés et l'omission des champs absents.

À confirmer après application du patch : compilation, Clippy strict, tests unitaires/E2E et documentation via `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`.

## Mise à jour du 27 novembre 2026 — consolidation de la phase 7

Le patch de phase 7 complète la couverture de journalisation des frontières applicatives :
les 120 entrées publiques `NemoApp::*_use_case` (y compris la variante avec progression),
ainsi que les cinq principaux points d'entrée/handlers de `nemo-web`, possèdent désormais
un span explicite avec un champ `operation`
stable et `skip_all`. Les arguments ne sont donc pas enregistrés
automatiquement. Le runner expose un `correlation_id` identique à l'identifiant d'opération
partagé avec les événements, puis enrichit le span avec `run_id`, `ai_operation_id` et
`target` au fil de l'exécution.

Le masqueur central `nemo_core::redact_secrets` traite maintenant les en-têtes
Authorization/Proxy-Authorization, les Bearer tokens, les clés API, les clés privées,
les mots de passe, les credentials et les variantes courantes de tokens dans les affectations
et champs JSON, sans tenir compte de la
casse. Les tests couvrent les formats, la casse, les chaînes Unicode et la préservation
des champs voisins. Le masquage reste explicite : tous les nouveaux champs de logs doivent
rester non sensibles ou passer par le helper/`Redacted<T>` ; aucun contenu de prompt ou de
réponse brute ne doit être journalisé.

L'initialisation du subscriber reste volontairement dans l'hôte : la CLI configure ses
couches et filtres ; `nemo-web`, bibliothèque sans binaire hôte propre, documente que
l'intégrateur doit initialiser `tracing`. Un contrôle statique vérifie les 120 spans et est
ajouté à `scripts/verify.sh` ainsi qu'à la CI.

Validation à effectuer après application : `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`, puis
`cargo fmt --all -- --check` après le formatage local. La phase 7 pourra être clôturée si
la compilation, Clippy strict, les tests workspace et rustdoc passent sur l'environnement
Fedora.


## Phase 8 — consolidation du moteur commun des opérations IA (27 novembre 2026)

Le patch de consolidation introduit le schéma de manifeste v3 avec migration à la lecture des
manifestes v1/v2. Il distingue désormais les tentatives fournisseur des évaluations locales de
parsing/validation, conserve les résultats de chaque évaluation, expose l'historique des
corrections et durcit l'écriture atomique/immuable des réponses et artefacts.

Les requêtes structurées sont rattachées à chaque tentative pour Digest One-Shot, Digest
Map/Reduce, Topics/Suggestions et Questions. Les reprises locales contrôlent la compatibilité
du modèle, de la version de prompt, du prompt système et du schéma, sans démarrer d'appel
fournisseur. Les états interrompus sont normalisés et une réponse brute écrite avant la mise à
jour du manifeste peut être récupérée depuis le dossier de la dernière tentative.

**Statut : implémentation préparée, validation Rust/workspace encore requise après application
du patch.** La phase ne doit être déclarée terminée qu'après `scripts/verify.sh` et les tests
fonctionnels de reprise sur un jeu de runs réel.
