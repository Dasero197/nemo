# Patch 027 — comparaison des runs digest

## Contrat

`nemo runs diff <run-ref>` compare le run de référence au run réussi immédiatement précédent de la même séance.

- Un run admissible doit posséder un manifeste `digest_run_manifest` au statut `needs_review`, une sortie `digest.json` dont l'empreinte correspond au manifeste et un job SQLite terminé avec validation `valid`.
- Les tentatives échouées, interrompues ou incomplètes ne sont jamais choisies comme base de comparaison.
- L'ordre des runs est établi depuis `created_at` RFC 3339 ; l'UUIDv7 départage deux horodatages identiques.
- Les éléments sont rapprochés uniquement par `id`. Un ID uniquement dans le run courant est ajouté ; un ID uniquement dans le précédent est supprimé ; un ID présent dans les deux est modifié si `kind`, `content`, `latex`, `explanation`, `topic_ids`, `evidence` ou `review_state` diffère.
- L'absence d'un précédent run valide est une erreur explicite, pas un rapport vide.

## Couverture des sources

Pour chaque run, le manifeste fournit les ressources disponibles (`source_ids`) et les éléments du digest apportent les ressources effectivement citées (`evidence[].resource_id`). Le rapport expose les deux listes, les ressources non citées, le nombre total de références de preuve et un pourcentage entier arrondi vers le bas (`sources citées / sources disponibles`). Il donne aussi les ressources ajoutées/retirées du paquet, nouvellement citées ou qui ne le sont plus, ainsi que la variation du nombre de preuves par ressource.

Une preuve qui référence une ressource absente du manifeste provoque un échec de comparaison : elle n'est pas ignorée.

## Invariants

- Commande en lecture seule : aucun snapshot de revue, digest, note, job, index ou contexte courant n'est modifié.
- Les artefacts JSON source des deux runs ne sont jamais réécrits.
- `--json` rend le rapport complet pour les scripts ; le rendu terminal fournit les compteurs, contenus changés et la couverture.
- Le rapprochement par ID est volontairement strict. Un changement d'ID est représenté par une suppression et un ajout, pas par une supposition de correspondance sémantique.

## Vérification

Le test d'intégration crée deux runs successifs d'une séance, vérifie les éléments ajoutés/supprimés/modifiés/inchangés, et contrôle les variations de couverture et de références de preuve. Un test CLI contrôle le parsing de `nemo runs diff <run-ref>`.
