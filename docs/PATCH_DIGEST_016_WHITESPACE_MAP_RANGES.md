# Patch Digest 016 — Plages Map composées uniquement d'espaces

## Symptôme

La reprise d'un run existant pouvait échouer sur une unité telle que `map-000017` avec `une plage de l'unité Map ne contient aucun texte exploitable`. Certaines extractions PDF/transcriptions contiennent de longues séquences de retours à la ligne. Le découpage peut isoler une plage entièrement blanche et la conserver dans un plan Map immuable.

## Corrections

- Les anciens plans immuables restent reprenables : le constructeur de requête conserve l'identité du chunk, mais produit `segments: []` pour une plage blanche au lieu d'échouer.
- Si le chunk contient également d'autres plages utiles dans la même unité, celles-ci restent ajoutées normalement aux `segments` du même chunk.
- Le prompt Map précise qu'un chunk sans segment n'apporte aucun contenu et ne peut soutenir aucun élément pédagogique. Le modèle peut donc retourner `items: []`, conformément au contrat existant.
- Les tests couvrent une plage blanche issue d'un long espace PDF, la conservation de l'identité du chunk et la réponse valide d'une unité sans texte exploitable.

## Compatibilité et immutabilité

Le planificateur et sa version ne changent pas dans ce correctif. C'est volontaire : modifier le contenu d'un plan pendant la reprise changerait son empreinte et empêcherait de réutiliser le pipeline checkpointé. Le plan immuable et ses SHA-256 restent inchangés. Les offsets et identifiants du paquet source sont conservés. Une plage blanche ne fournit aucune preuve et ne peut pas soutenir un élément pédagogique.

## Vérification

```bash
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest::map::tests
NEMO_SKIP_FORMAT=1 cargo test -p nemo-app digest_context_tests::digest_run_resume_reuses_map_checkpoints_and_retries_only_failed_reduce_units
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```
