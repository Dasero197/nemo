# Patch 037 — Fondation de la banque de questions

## Portée

Première tranche de la Phase 5. Elle construit le contrat métier et la persistance versionnée sur les tables de questions déjà présentes dans la migration fondatrice. Elle ne livre pas encore la CLI `questions`, la sélection du quiz ou la notation.

## Fichiers principaux

- `nemo-domain` : types et validation des questions, options, preuves et versions ; nouveaux IDs UUIDv7.
- `nemo-core` : `QuestionRepository`, ajouté au port agrégé `NemoRepository`.
- `nemo-store` : migration 0007 et méthodes transactionnelles de création, lecture, révision et transition de versions.
- Tests du domaine et du repository : règles de réponse, preuves, frontières de cours, immutabilité et activation.

## Validation locale

Après application, exécuter `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`. La toolchain Rust n'étant pas disponible dans l'environnement de génération du patch, la compilation et Clippy doivent être confirmés sur la Fedora de référence. Les migrations SQL 0001 à 0007 et les triggers d'intégrité 0007 ont été exécutés et vérifiés avec SQLite.
