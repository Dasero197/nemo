# Patch 002 — Ingestion et stockage des ressources

## Portée

Ce patch démarre la Phase 1 du contrat NEMO v1.0. Il implémente l'import local explicite d'un fichier, la détection de type par signature, l'empreinte SHA-256, la copie atomique dans le vault, la déduplication par cours et les associations many-to-many avec les séances.

## Commandes livrées

```bash
nemo ingest add <PATH> --source <SOURCE_KIND> [--course REF] [--session REF]
nemo doc add <PATH> --source <SOURCE_KIND> [--course REF] [--session REF]
nemo doc list [--all | --course [REF] | --session [REF]]
nemo doc show <RESOURCE_REF>
nemo doc link <RESOURCE_REF> <SESSION_REF>...
nemo doc unlink <RESOURCE_REF> <SESSION_REF>
```

`nemo doc list` affiche les ressources de la séance courante ; s'il n'y a pas de séance courante, elle affiche celles du cours courant, et échoue clairement si aucun des deux n'est sélectionné. `--session` et `--course` peuvent recevoir une référence explicite ou, sans valeur, reprendre respectivement la séance ou le cours courant. Pour consulter toute la bibliothèque, y compris les ressources sans association, utiliser `nemo doc list --all` ; ces ressources peuvent ensuite être rattachées avec `nemo doc link <RESOURCE_REF> <SESSION_REF>`. Les modes `--all`, `--course` et `--session` ne se combinent pas. Toutes ces vues donnent le nom, la référence, l'empreinte et le chemin du fichier, ainsi que le cours et les séances associées (référence, date et titre). Pour ouvrir l'original à partir de sa référence, utiliser `nemo doc open <RESOURCE_REF>`.

`--source` est obligatoire. Il distingue la provenance intellectuelle (`professor_lecture`, `professor_material`, `exercise`, `personal_note`, `external_reference`, `other`) du format matériel détecté. Une cible `--course` ou `--session` est obligatoire si aucun cours n'est sélectionné dans le contexte courant. Un `--session` déduit le cours et vérifie la cohérence des associations.

## Garanties

- Les originaux externes ne sont jamais modifiés.
- Les signatures PDF, images, audio, Office et texte sont inspectées ; l'extension seule ne détermine pas le type.
- Les fichiers sont copiés dans `academic-years/<année>/courses/<cours>/materials/<material-id>/original.<ext>` par fichier temporaire et renommage atomique.
- SHA-256 et taille sont persistés. Une nouvelle importation du même contenu dans le même cours réutilise la ressource.
- Les liens séance–ressource sont idempotents, atomiques et limités au cours propriétaire.
- Les fichiers sources symboliques et les destinations non sûres sont rejetés.
- Un manifeste `metadata.json` conforme à `schemas/material-manifest.schema.json` est écrit à côté de l'original ; le dossier `extracted/` est créé pour les futures dérivations.
- L'association est refusée pour un cours ou une séance archivée ; un lot de liens invalide est annulé en entier.

## Hors périmètre

Import interactif, découverte automatique de cibles, ingestion par lots, extraction de texte, OCR, transcodage audio, indexation FTS de contenus extraits et recherche `find` seront livrés séparément. Aucun traitement coûteux ne démarre lors de l'import. Les commandes `find` sur les contenus, `ls` générique, extraction PDF, OCR et traitement audio restent séparés.
