# Patch 052 — parcours CLI de quiz, statistiques et export Anki

## Objectif

Brancher le moteur déterministe et la persistance SQLite sur les cas d'usage
applicatifs et le CLI, sans ajouter de dépendance à un fournisseur IA ni au Web.

## Commandes

Démarrer une session :

```bash
nemo quiz --course <course-ref> --topic regularisation --count 5 --mode deterministic
```

Sans `--course`, Nemo utilise le cours courant ou le cours actif unique. Le filtre
`--topic` est inclusif et peut être répété. Les versions actives approuvées sont
sélectionnées ; la correction utilise la clé figée dans le plan enregistré.

Pour les scripts et le test non interactif :

```bash
nemo --json quiz --course <course-ref> --count 2 --mode deterministic \
  --no-interactive --answer a --answer b
```

Chaque `--answer` correspond à une question dans l'ordre affiché. Une multi-
sélection accepte `a,c`; `pass`, `-` ou une valeur vide enregistre une question
passée. Un démarrage sans toutes les réponses laisse une session `in_progress`.

Reprendre ou consulter :

```bash
nemo quiz resume <quiz-session-ref>
nemo quiz show <quiz-session-ref>
nemo quiz abandon <quiz-session-ref>
nemo quiz sessions --course <course-ref>
```

Statistiques déterministes :

```bash
nemo stats --course <course-ref> --topic regularisation --sessions
```

Le filtre `--topic` est inclusif et répétable. Les agrégats ne comptent que les sessions terminées. Les sessions abandonnées et
les réponses des sessions incomplètes sont conservées mais exclues des scores.

Exporter les questions actives approuvées :

```bash
nemo quiz export-anki --course <course-ref> --output revision.tsv
```

Le fichier ne comporte pas d'en-tête ; les trois colonnes sont recto, verso et tags, prêt à être importé
avec le séparateur tabulation dans Anki. Un fichier existant n'est jamais écrasé.

## Validation ciblée

```bash
cargo test -p nemo-app quiz_application_flow_persists_answers_stats_and_anki_cards
cargo test -p nemo-cli quiz_and_stats_commands_parse_the_phase_five_contract
cargo test -p nemo-cli scripted_quiz_cli_flow_completes_and_persists_a_session
cargo test -p nemo-cli quiz_answer_and_anki_tsv_fields_are_normalized
cargo test -p nemo-cli anki_export_does_not_overwrite_an_existing_file
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Les tests applicatif et CLI construisent un cours, une notion, une ressource et une question,
approuve la version, démarre un quiz, enregistre une réponse, termine la session,
vérifient la correction, la session persistée, les statistiques filtrées puis les cartes Anki. Le test workspace reste requis
pour valider les adaptateurs SQLite, les CLI et les tests de non-régression.

## Limites volontairement conservées

Ce patch livre le parcours déterministe complet. La composition assistée par LLM
et le serveur web Axum restent séparés : ils doivent réutiliser les mêmes plans,
sessions et cas d'usage, sans dupliquer la correction. Le serveur LAN avec QR,
token et TTL appartient à la phase 6.
