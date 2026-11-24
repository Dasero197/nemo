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
| 5. Contrats applicatifs | `ApplicationResult` et les types d'événements/actions existent déjà dans `nemo-core`; leur adoption n'est pas uniforme. | Aucun changement de contrat dans ce patch. Intégration différée pour ne pas mélanger refactorisation structurelle et évolution de comportement. |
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
