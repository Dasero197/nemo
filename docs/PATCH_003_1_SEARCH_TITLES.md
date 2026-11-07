# Patch 003.1 — Titres des résultats de recherche

## Problème corrigé

Le port `SearchRepository::index_document` recevait un titre, mais `search_documents` ne le persistait pas. La recherche retournait donc l'identifiant cible à la place du titre.

## Correction

- Migration SQLite v3 : ajout de `search_documents.title`.
- Backfill depuis `materials.original_name`, avec `target_id` comme repli.
- `index_document` insère et met à jour titre et contenu dans la même instruction.
- `search_documents` retourne le titre persisté.
- Les migrations v1 et v2 restent inchangées.
- `NEMO_SKIP_FORMAT=1` permet les contrôles de code sans lancer rustfmt ; le formatage complet est réservé à la fin du développement.

## Vérification intermédiaire

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh
```

Le `cargo fmt --all` complet sera exécuté une seule fois à la clôture du développement.
