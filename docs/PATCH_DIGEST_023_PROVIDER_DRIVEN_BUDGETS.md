# Patch Digest 023 — budgets entièrement pilotés par les profils provider

## Objectif

Éliminer les plafonds de tokens et valeurs de budget attachés à un modèle ou intégrés aux algorithmes Map-Reduce. Les seules capacités du modèle sont les valeurs explicitement déclarées dans le profil provider. L'algorithme commun dérive les budgets depuis ces capacités et les ratios persistés dans le même profil.

## Données de profil

- `max_context_tokens` : contexte maximal déclaré pour le modèle et l'endpoint du profil.
- `max_supported_output_tokens` : capacité de sortie maximale déclarée pour ce modèle.
- `digest_budget_ratios` : ratios génériques par défaut, enregistrés dans le profil et ajustables indépendamment pour chaque provider.
- `runtime` : limites RPM/TPM, concurrence et cooldown du profil ; l'estimation TPM utilise le ratio de tokenisation de cette même configuration.

Les profils historiques dépourvus de capacités ne reçoivent aucune capacité supposée. Dans l’état actuel du dépôt, les ratios génériques sont chargés depuis `config/defaults.json` (`llm.digest_budget`) ; à la première sauvegarde du profil, ils sont sérialisés dans `providers.toml`.

## Algorithme

Le même calcul est appliqué aux types Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp, sans condition sur le nom du modèle.

1. Réserver une part du contexte aux instructions, au schéma et aux métadonnées.
2. Estimer l'entrée complète du one-shot et la sortie attendue avec les ratios du profil. Sélectionner le one-shot uniquement si les deux budgets tiennent ; sinon utiliser Map-Reduce.
3. Calculer la taille cible Map depuis le contexte disponible, l'overlap depuis la taille Map, et la sortie Map depuis la capacité de sortie.
4. Calculer l'entrée Reduce, la sortie initiale, le fan-in et le plafond d'escalade à partir des mêmes capacités et ratios. Le plan Reduce regroupe les fragments selon le nombre d'enfants dérivé et le budget agrégé réel.
5. Réessayer une sortie tronquée en multipliant le budget par `output_escalation_multiplier`, sans dépasser la capacité du profil et la capacité regroupable des niveaux suivants.
6. Appliquer à chaque fallback les capacités et ratios de son propre profil ; le registre vérifie qu'il peut satisfaire les budgets de la route principale.

## Paramètres de ratios

Tous les paramètres qui influencent la répartition de tokens sont des diviseurs, numérateurs, dénominateurs ou multiplicateurs configurés par profil : réserve du contexte, seuil d'entrée one-shot, estimation de sa sortie, taille/overlap/sortie Map, entrée/sortie/fan-in Reduce, escalade et estimation UTF-8. Aucun nombre de tokens pour Gemini, Anthropic, OpenAI ou un runtime local n'est déduit du nom ou du type de provider.

## Commandes de migration

Après installation, chaque profil doit déclarer explicitement ses capacités. Les ratios génériques sont ajoutés et persistés lors de cette sauvegarde ; aucune commande de ratios n'est nécessaire tant qu'on conserve les valeurs par défaut.

```bash
nemo config providers set-model-limits <profile-id> \
  --max-context-tokens <capacité-documentée> \
  --max-output-capacity-tokens <capacité-documentée>

nemo config providers list
```

Pour personnaliser un ratio, utiliser `nemo config providers set-digest-ratios <profile-id>` avec les champs souhaités.

## Compatibilité et limites

- `digest.max_output_tokens` est désormais obsolète et ignoré ; les budgets proviennent du profil effectif.
- Les checkpoints Map existants restent réutilisables lorsqu'on ajuste les ratios ; seules les unités non exécutées sont contrôlées avec les budgets courants.
- Les plans Reduce déjà persistés restent immuables ; une nouvelle exécution reprend les Map validés et génère ses propres plans Reduce depuis le profil courant. Les historiques de tentative ne sont pas écrasés. Un modèle différent ne peut pas être injecté ponctuellement via `--model` : il doit être enregistré dans un profil dédié avec ses propres capacités et ratios.
- Les valeurs fixes restantes dans la persistance (tailles maximales d'artefacts, identifiants, plafonds de sécurité anti-fichier/pathologique) sont des garde-fous de sûreté et d'intégrité ; elles ne servent pas à calculer les budgets de tokens ou le choix one-shot/Map-Reduce.
- Les estimations UTF-8 sont une approximation déclarée par profil. Si une API expose un tokenizer ou `countTokens`, cet estimateur pourra être remplacé/augmenté ultérieurement par un compteur fournisseur, sans modifier l'algorithme de répartition.
