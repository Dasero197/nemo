# Patch 045 — persistance du moteur de quiz

## Objectif

Brancher le moteur métier `nemo-quiz` sur le port `QuizRepository` et sur SQLite, sans ajouter encore les commandes CLI.

## Modèle livré

- `QuizPlanRecord` persiste le plan complet, les candidats, l'ordre, les justifications et les UUID exacts des versions approuvées.
- `QuizSession` persiste une tentative avec ses états `in_progress`, `completed` ou `abandoned`.
- `QuizAnswer` conserve les choix, la version exacte, la correction, la durée et l'horodatage.
- `QuizHistorySnapshot` est recalculé depuis les réponses de sessions terminées, par couple question/version et par thème.

## Intégrité et reprises

La migration 0008 est additive et enrichit les anciennes réponses avec l'UUID de version lorsqu'il existe. Les anciennes sessions incomplètes deviennent abandonnées ; les sessions terminées conservent leurs données statistiques disponibles. Les plans passent par un état de construction transitoire dans la transaction puis sont scellés en `ready`; aucune question ne peut être ajoutée ensuite. Les réponses sont immuables. Une nouvelle session vérifie encore l'état actif/approuvé et l'absence de signalement en attente. Une session démarrée reste attachée à son plan même si une version ultérieure est approuvée.

Les opérations de création du plan et de la session, l'enregistrement d'une réponse identique, la finalisation et l'abandon sont rejouables sans créer de doublon. Une réponse différente ne peut pas écraser la première. La finalisation n'est autorisée qu'après une réponse par question et calcule le score sans IA. Les sessions incomplètes/abandonnées sont exclues des statistiques.

## Validation attendue

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Les tests couvrent le gel de versions, la correction locale, l'idempotence, le contrôle des signalements, la finalisation atomique, l'exclusion des tentatives abandonnées et l'application de la migration sur une base antérieure.
