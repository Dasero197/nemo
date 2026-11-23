# Patch 034 — Contrat de capacités et de comptage des providers

## Objectif

Enrichir chaque profil provider avec les informations techniques nécessaires aux prochaines phases du moteur de budget adaptatif, sans ajouter de capacités propres à un modèle dans le code Rust.

> État du dépôt : ce document conserve le périmètre historique du patch 034. Les
> phases 035–041 sont également intégrées ; les backends locaux, la comptabilisation
> des requêtes complètes, les planificateurs adaptatifs et les commandes de diagnostic
> sont décrits dans [LLM_PROVIDERS.md](./LLM_PROVIDERS.md).

## Champs ajoutés au profil

- `max_input_tokens` : plafond d'entrée distinct lorsqu'il diffère de la fenêtre de contexte.
- `model_contract.context_accounting` : `shared_window` ou `separate_input_output`.
- `model_contract.context_utilization_percent` et `output_utilization_percent` : plafonds d'utilisation déclarés par le profil.
- `model_contract.context_safety_reserve_tokens` et `output_safety_reserve_tokens` : réserves fixes retirées des budgets utilisables.
- `model_contract.max_estimation_error_percent` : tolérance maximale des estimateurs non exacts.
- `model_contract.tokenizer` : backend, encodage, fichier local, révision, empreinte, périmètre, repli estimateur et incertitude.
- `model_contract.request_accounting` : overhead fixe, par message et par outil, ainsi que politique multimodale.

Le sous-contrat `model_contract` porte `schema_version = 1`. Les profils historiques qui n'ont pas encore `max_input_tokens` ou `model_contract` restent lisibles. Dans l’état actuel du dépôt, ces valeurs génériques sont centralisées dans `config/defaults.json` et chargées une seule fois par `nemo-config`. Le prochain enregistrement du profil persiste les champs effectifs. La version du registre reste 1 car cette évolution est additive et n'altère pas les anciennes valeurs.

## Budgets

`ProviderProfile::digest_token_budgets` applique désormais les plafonds d'utilisation configurés au contexte et à la sortie. En mode `shared_window`, les budgets d'entrée et de sortie sont bornés par la même fenêtre. En mode `separate_input_output`, les capacités d'entrée et de sortie sont bornées indépendamment. `max_input_tokens`, lorsqu'il est déclaré, réduit la capacité d'entrée effective sans modifier la capacité de sortie.

Les anciens ratios de `digest_budget_ratios` continuent temporairement à piloter les répartitions spécifiques One-Shot/Map/Reduce. Leur remplacement par une planification fondée sur la taille réelle des requêtes est prévu dans les phases 036–039. Le backend tokenizer déclaré dans le profil est un contrat de configuration ; son exécution locale sera livrée en phase 035.

## Commandes

```bash
nemo config providers set-model-limits <profile-id> \
  --max-context-tokens <tokens> \
  --max-input-tokens <tokens> \
  --max-output-capacity-tokens <tokens> \
  --context-accounting shared-window \
  --context-utilization-percent <1-100> \
  --output-utilization-percent <1-100> \
  --max-estimation-error-percent <0-100>

nemo config providers set-tokenizer <profile-id> \
  --backend provider-estimate|tiktoken|hugging-face|sentencepiece|provider-reported \
  --counting-scope text-only|chat-messages|chat-messages-and-tools|provider-specific

nemo config providers set-request-accounting <profile-id> \
  --fixed-overhead-tokens <tokens> \
  --per-message-overhead-tokens <tokens> \
  --per-tool-overhead-tokens <tokens> \
  --multimodal-accounting unsupported|provider-reported|configured-estimate

nemo config providers list
```

`set-tokenizer` enregistre les métadonnées ; les backends locaux effectifs sont installés et branchés au comptage dans la phase 035. `provider-estimate` continue d'utiliser l'estimateur actuel du profil jusqu'à cette phase. Les options omises ne modifient pas les autres champs.

## Validation

- Les pourcentages d'utilisation sont compris entre 1 et 100.
- L'incertitude est bornée et ne peut pas dépasser la tolérance maximale du contrat pour l'estimateur de ratio.
- `max_input_tokens` ne peut pas dépasser `max_context_tokens`.
- Tiktoken exige un identifiant d'encodage.
- Hugging Face et SentencePiece exigent un fichier tokenizer et son empreinte SHA-256.
- Les profils fallback continuent d'être évalués avec leurs capacités et leurs budgets calculés propres.

## Non-objectifs de cette phase

- Aucun tokenizer Rust externe n'est encore intégré.
- Aucun comptage exact du wire format des différentes APIs n'est encore prétendu.
- Aucun changement du plan Map ou Reduce historique n'est effectué.
- Les overheads et politiques multimodales sont persistés mais seront consommés par le Prompt Accounting Engine des phases 035–036.

## Phases 035–041 — Implémentation intégrée

Le moteur adaptatif est désormais disponible sous les contrats locaux suivants :

- `nemo_llm::adaptive::{LocalTokenizer, CanonicalPrompt, BudgetEngine}` pour le comptage, la comptabilité canonique et les budgets sûrs ;
- `nemo_llm::adaptive::{PercentileStats, AdaptiveUsageRecord, percentile_stats}` pour la calibration P50/P90/P95 sans contenu brut ;
- une sélection One-Shot/Map-Reduce fondée sur le prompt complet mesuré ;
- un regroupement Reduce borné par le budget réel du groupe et par une limite dérivée du profil ;
- les diagnostics `nemo config providers inspect`, `nemo digest plan`, `nemo digest estimate`, `nemo digest runs show` et `nemo digest usage`.

Les backends `tiktoken`, Hugging Face, SentencePiece et `provider-reported` restent déclarés dans le contrat. Nemo vérifie localement les vocabulaires fichier par SHA-256 et utilise un estimateur calibré avec borne supérieure lorsque le fichier exact ou l'encodage n'est pas disponible. Aucun appel réseau n'est nécessaire au fonctionnement normal du comptage.
