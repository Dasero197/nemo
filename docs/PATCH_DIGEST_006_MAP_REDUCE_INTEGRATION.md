# Patch 006 — Intégration du pipeline Map-Reduce au digest

## Objectif

Raccorder les fondations de segmentation, Map, checkpoints et Reduce au flux
`run_digest()` sans retirer le chemin de génération historique.

## Sélection du mode

Le mode est décidé avant la création du run à partir de l'estimation déterministe
`UTF-8 / 3` produite par le planificateur et du budget d'entrée retenu pour le
fournisseur actif.

- Contexte déclaré : contexte maximal moins `max_output_tokens` et une marge
  de 2 048 tokens pour les instructions, le schéma et les métadonnées.
- Contexte inconnu : budget local conservateur de 12 000 tokens. Cette valeur
  est une politique Nemo, pas une capacité garantie du fournisseur.
- Estimation inférieure ou égale au budget : `single_shot`.
- Estimation supérieure au budget : `map_reduce`.

Le `single_shot` continue d'utiliser le prompt `digest-v2` et le même parseur
local. Le paquet préparé, les preuves et le workflow de revue restent inchangés.

## Exécution Map-Reduce

1. Le plan de génération est recalculé depuis le paquet préparé et son SHA-256.
2. Chaque unité Map est envoyée séparément au fournisseur structuré sélectionné.
3. Chaque résultat Map est validé et enregistré avec ses requêtes, réponses,
   résultats et checkpoints sous `pipeline/map/`.
4. Les fragments sont consolidés par niveaux Reduce bornés. Les plans, requêtes,
   réponses et résultats Reduce sont conservés sans écrasement sous
   `pipeline/reduce/`.
5. Des plafonds de sortie par étape sont calculés depuis le budget d'entrée :
   les fragments Map et Reduce restent assez compacts pour permettre leur
   regroupement. Les valeurs effectives figurent dans `request.json`.
6. Les preuves du fragment final sont résolues dans le paquet source immuable,
   puis converties en `DigestDraft` version 2.
7. Le digest final reste `needs_review`; aucune approbation automatique n'est
   introduite.

## Limites de cette étape

- Les unités Map sont exécutées séquentiellement.
- Le checkpoint et la reprise au niveau Map sont fournis par
  `DigestPipelineStore`; le flux de reprise interactif d'un run interrompu
  n'est pas encore raccordé à la CLI.
- Les artefacts Reduce sont persistés, mais leurs checkpoints de reprise
  dédiés seront ajoutés dans une étape ultérieure.
- Un budget Map-Reduce inférieur à 1 024 tokens est refusé avant le premier
  appel LLM afin d'éviter de produire des fragments impossibles à consolider.
- Retry, backoff, fallback multi-fournisseurs et gestion TPM/RPM ne sont pas
  activés par ce patch.
- L'estimateur UTF-8/3 reste une heuristique, pas un tokenizer BPE du modèle.

## Validation

Le test d'intégration utilise un fournisseur LLM simulé. Il vérifie que les
petits paquets conservent le single-shot et qu'un paquet volumineux déclenche
Map puis Reduce, avec persistance des index, des réponses et du manifeste Map.
Aucun secret ni appel réseau réel n'est nécessaire.
