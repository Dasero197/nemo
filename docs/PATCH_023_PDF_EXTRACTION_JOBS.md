# Patch 023 — extraction PDF traçable

## Objectif

Raccorder la première extraction PDF à la fondation de jobs/runs sans changer le
comportement de sélection des pages par l'adaptateur Poppler/Tesseract.

## Changements

- `nemo extract` crée un job `extraction` ciblant la ressource PDF.
- Chaque lancement crée un run distinct avec les options OCR et le chemin du manifeste
  d'entrée.
- L'empreinte SHA-256 et la taille de la ressource sont vérifiées avant et après le
  traitement.
- Le résultat est publié atomiquement sous
  `materials/<material-id>/derived/extractions/run-<run-id>/extraction.json`.
- Le JSON est versionné (`pdf-extraction.schema.json`) et utilise le chemin relatif de la
  ressource, pas un chemin absolu propre à la machine.
- Le texte extrait est indexé dans FTS5 sous le type `extraction`, avec la limite de
  2 Mio déjà utilisée par les index textuels.
- Une erreur d'extraction finalise le job et le run en échec ; elle ne produit pas de run
  réussi avec une sortie partielle.
- La sortie CLI expose les références job/run et l'emplacement de l'artefact. `--output`
  reste un export supplémentaire et n'écrase jamais un fichier existant.

## Hors périmètre conservé explicitement

- OCR des zones image présentes sur une page qui contient déjà du texte natif ;
- conservation simultanée de blocs natifs et OCR pour les pages mixtes ;
- coordonnées/bounding boxes et hash de rendu par page ;
- timeout, heartbeat et progression native des sous-processus Poppler/Tesseract ;
- extraction DOCX/PPTX et OCR manuscrit.

Ces points restent des incréments Phase 3 et ne sont pas déclarés livrés par ce patch.

## Tests ajoutés

- succès : job/run terminés, manifeste de sortie, hash source inchangé, index FTS5
  consultable et chemin relatif portable ;
- échec : sortie sans page exploitable, job et run conservés en état `failed`.

## Validation locale

```bash
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Le patch ne formate pas automatiquement le workspace et ne crée aucun commit.
