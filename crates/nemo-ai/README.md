# nemo-ai

`nemo-ai` est le socle transversal des opérations d'intelligence artificielle de Nemo.
Cette première phase ajoute la crate en parallèle : `nemo-llm`, les services métier
et leurs chemins d'exécution historiques restent inchangés.

## Frontière architecturale

Les consommateurs déclarent la sémantique de leur opération via `AiOperationStrategy` :

- `operation_type`, `capability` et `semantic_version` identifient le traitement ;
- `build_one_shot` construit la requête sémantique globale ;
- `map_items` expose les unités métier atomiques ;
- `build_map` et `build_reduce` construisent les requêtes sémantiques ;
- `split_oversized_item` permet au métier de subdiviser un élément indivisible ;
- `validate_stage_result` et `finalize` vérifient et assemblent le résultat métier.

Le moteur choisit le mode One-Shot ou Map/Reduce, calcule les budgets, forme les lots,
exécute les requêtes, persiste les opérations et checkpoints et émet des événements.
Le trait n'expose volontairement ni provider, ni budget technique, ni client HTTP.

## Capacités et protocoles

`AiCapability` décrit la fonction du modèle (`text_generation`, `decision`,
`transcription`, `embeddings`). `ProviderKind` décrit le protocole de transport
(Anthropic, Gemini, OpenAI, Ollama, etc.). Un profil peut déclarer plusieurs capacités.
Les defaults sont résolus indépendamment par capacité.

## Phase de coexistence

Cette crate est construite sans rebrancher les consommateurs existants. Elle doit être
compilée, testée et auditée pour la parité avant toute migration. La présence d'un
contrat de capacité `transcription` ou `embeddings` ne signifie pas que les adaptateurs
spécialisés correspondants sont déjà implémentés : les adaptateurs de génération
structurée sont le premier chemin pris en charge.
