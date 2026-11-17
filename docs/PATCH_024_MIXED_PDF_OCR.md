# Patch 024 — OCR complémentaire des PDF mixtes

## Objectif

Respecter le contrat §4.6 et §8.4 : une page qui contient déjà du texte natif peut aussi contenir une image avec du texte. La présence de quelques caractères natifs ne doit donc pas suffire à exclure l'OCR.

## Comportement

- Le passage `pdftotext` reste toujours le premier passage et chaque page native est conservée.
- Avec `--ocr` uniquement, `pdfimages -list` détecte les pages contenant des images intégrées.
- Les images incorporées de ces pages sont extraites via `pdfimages` puis OCRisées séparément par Tesseract, sans ré-OCRiser le texte natif de toute la page.
- Une page sans image intégrée mais dont le texte natif comporte moins de 24 caractères alphanumériques est rendue avec `pdftoppm` puis OCRisée.
- Les blocs gardent `origin=native|ocr`, un index stable par page et un index d'image pour les OCR issus d'une image extraite. Le texte agrégé de la page reste disponible pour FTS5 et la préparation du digest.
- Les blocs OCR strictement identiques après normalisation Unicode/casse/ponctuation sont supprimés. Une phrase OCR d'au moins 18 caractères et trois mots entièrement contenue dans le texte natif est également considérée comme doublon sûr. Un chevauchement lexical partiel est seulement signalé ; les blocs restent disponibles afin de ne pas perdre une information potentiellement nouvelle.
- L'original PDF est toujours vérifié par empreinte avant et après traitement.

## Artefact

Le schéma devient `pdf-extraction-v2`. Il documente la stratégie OCR, les pages tentées, les pages mixtes, les blocs, les suppressions exactes et les chevauchements possibles.

## Limites restantes

Les coordonnées des blocs, les confiances Tesseract par mot, le hash de page, les timeouts de sous-processus et la progression fine ne sont pas encore fournis. Les PDF réels complexes (tableaux, formules, fonds en image, rotations, images masquées) doivent encore être vérifiés sur un corpus représentatif. L'OCR reste optionnel et non activé par défaut.

## Tests ajoutés

- Détection des numéros de pages contenant des images à partir des lignes `image` de `pdfimages -list`, sans prendre les lignes `mask`/`smask` comme sources candidates.
- Sélection OCR pour les pages à texte natif absent/faible.
- Conservation indépendante des blocs natifs et OCR sur une page mixte.
- Suppression d'un doublon normalisé sûr et conservation d'un OCR partiellement chevauchant.
- Conservation d'états distincts pour pages OCR et pages vides.
