# PATCH 000 — bootstrap Phase 0

## Objectif

Créer un workspace Rust reproductible et poser les frontières architecturales sans introduire les moteurs lourds ou des fonctionnalités non vérifiées.

## Inclus

- six crates fondation ;
- entités et identifiants initiaux ;
- port repository ;
- adaptateur SQLite et migration de base ;
- initialisation du vault et primitives fichier ;
- cas d'usage année/cours/séance/contexte/doctor ;
- commandes CLI Phase 0 ;
- scripts et documentation de développement.

## Hors périmètre

Tous les imports, pipelines média, audio, transcription, OCR, génération IA, revue, quiz, interface web, exports et sauvegardes complètes.

## Critères d'acceptation à exécuter sur l'environnement Rust cible

- [ ] `cargo fmt --all -- --check` passe.
- [ ] `cargo check --workspace --all-targets --all-features` passe.
- [ ] Clippy strict passe sans avertissement.
- [ ] Tous les tests passent, y compris migration SQLite et FTS5.
- [ ] `cargo doc --workspace --no-deps --all-features` passe sans avertissement.
- [ ] Initialisation du vault ne modifie pas un vault préexistant.
- [ ] Création année → activation → cours → séance fonctionne.
- [ ] Le contexte courant est persistant entre deux invocations CLI.
- [ ] Doctor reporte l'intégrité SQLite et FTS5.
- [ ] Le chemin `.nemo/state.sqlite3` n'est pas suivi par Git.

## Notes de validation

L'environnement de génération ne dispose pas de `rustc`/`cargo`. Le développeur cible doit exécuter `scripts/verify.sh` et retourner le rapport. Les correctifs liés au compilateur seront faits dans un patch correctif distinct si nécessaire.
