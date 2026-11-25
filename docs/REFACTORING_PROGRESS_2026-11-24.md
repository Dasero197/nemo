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
| 5. Contrats applicatifs | `ApplicationResult` et les types d'événements/actions existaient dans `nemo-core`; leur adoption n'était pas uniforme. | Tranches 5.1–5.2 : `ListCoursesInput`, `ListYearsInput` et `ListSessionsInput` sont des entrées sérialisables strictes ; les trois cas d'usage de liste renvoient `ApplicationResult`; la CLI les utilise sans modifier ses sorties. Les résultats typés sont testés contre les méthodes historiques, dont la résolution des séances via le contexte actif. `run_with_events` adapte les callbacks de progression au flux `OperationEvent`; `ApplicationFailure` fournit des codes stables et des messages génériques non sensibles. Les actions d'interaction sont désérialisables et vérifiables contre leur demande. Les autres cas d'usage restent à migrer. |
| 6. Présentation | Pretty/JSON et certains modèles de présentation sont déjà présents dans la CLI. | Aucun renderer nouveau ni changement de sérialisation ; les traitements sont simplement raccordés à la structure CLI. La parité devra être validée par les tests d'intégration. |
| 7. Journalisation | Le subscriber est initialisé par la CLI ; instrumentation applicative partielle. | Initialisation existante conservée dans le dispatch. Instrumentation transversale, corrélation et tests de non-divulgation reportés. |
| 8. Moteur commun IA | `ai_operations.rs` fournit déjà une persistance partielle des opérations et résultats intermédiaires. | Pas de migration des Digest/Topics/Questions/Suggestions dans ce patch. Les transitions, reprises et corrections versionnées requièrent des tests métier dédiés. |
| 9. Runs et accumulation | Les runs et une partie de leur historique sont persistés. | Pas de changement de modèle de données ni d'agrégation multi-runs. À traiter après stabilisation du moteur commun. |
| 10. Finalisation fonctionnelle | Fonctionnalités CLI existantes, couverture et cohérence variables selon commandes. | Aucun changement fonctionnel volontaire ; ce patch vise les frontières de modules. |
| 11. Documentation et validation | Documentation existante. | Ajout de ce relevé d'état. Vérification Rust complète non exécutable dans l'environnement de préparation si Cargo/rustfmt/Clippy sont absents ; la commande canonique est fournie dans la réponse. |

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
