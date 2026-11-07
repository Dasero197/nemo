# Patch 003 — Recherche plein texte FTS5

## Périmètre

- Migration SQLite 0002 : synchronisation des tables `search_documents` et `search_fts` via triggers.
- Recherche multi-termes accent-insensible, avec construction sûre de la requête FTS depuis du texte utilisateur.
- Indexation des noms, provenances et types de ressources ; contenu UTF-8 des ressources texte jusqu'à 2 Mio.
- Commandes `nemo find <QUERY> [--limit N]` et `nemo index rebuild` (réindexe aussi les ressources déjà présentes dans le vault, y compris les imports antérieurs).
- Tests de migration depuis le schéma v1, d'accents, de mise à jour et d'intégration d'un import texte.

## Limites explicites

Les PDF, audios et documents bureautiques ne sont pas encore indexés en contenu : ils attendent les phases d'extraction/OCR/transcription. Les fichiers texte de plus de 2 Mio gardent leur nom et leurs métadonnées dans l'index, mais pas leur contenu complet. L'index demeure local et déterministe.

## Vérification

```bash
cargo fmt --all
./scripts/verify.sh
./scripts/patch-report.sh
```
