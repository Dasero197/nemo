# nemo-ai

`nemo-ai` est le socle transversal des opérations d'intelligence artificielle de Nemo.
C'est le seul accès aux fournisseurs IA du workspace : l'ancienne crate `nemo-llm`
est supprimée. La CLI obtient ses routes de `AiEngine::structured_route`
(configuration `ai/providers.toml`, profils, quotas, retries, cooldowns,
fallbacks), et toutes les opérations IA de `nemo-app` (Digest, questions
sources, enrichissement, brouillons de questions, suggestions de topics) sont
exécutées par `AiExecutionEngine` à travers une `AiOperationStrategy`.

Le guide utilisateur du moteur (règle de relance, commandes `nemo ai`,
emplacements persistés) est dans [`docs/nemo-ai-engine.md`](../../docs/nemo-ai-engine.md).

## Frontière architecturale

Les consommateurs déclarent la sémantique de leur opération via `AiOperationStrategy` :

- `operation_type`, `capability` et `semantic_version` identifient le traitement ;
- `build_one_shot` construit la requête sémantique globale ;
- `map_items` expose les unités métier atomiques ;
- `build_map` et `build_reduce` construisent les requêtes sémantiques ;
- `split_oversized_item` permet au métier de subdiviser un élément indivisible ; chaque subdivision doit réduire strictement le contenu pour garantir une progression ;
- `accept_stage_result` valide (et peut normaliser) la réponse d'une étape avant son checkpoint ;
- `finalize` assemble le résultat métier final ;
- `reduction` choisit la consolidation : `AiReduction::Model` (par défaut, Reduce par
  le modèle via `build_reduce`) ou `AiReduction::Local` (fusion déterministe par
  `reduce_locally`, sans appel IA) ;
- `passthrough_single_reduce_child` permet de transmettre sans appel un groupe Reduce
  d'un seul enfant.

Dans Nemo, la stratégie `digest` consolide par le modèle ; `digest_source_questions`,
`digest_enrichment`, `question_drafts` et `topic_suggestions` consolident localement.

Le moteur choisit le mode One-Shot ou Map/Reduce, calcule les budgets, forme et
re-mesure les lots, exécute les requêtes, persiste les opérations et checkpoints et
émet des événements. Les identifiants des unités Map doivent être non vides et
uniques. Le trait n'expose volontairement ni provider, ni client HTTP, ni budget
technique, ni mécanisme de runtime. Le moteur reste seul responsable de vérifier le
prompt complet avant chaque appel. `map_items` et les constructeurs de prompts doivent
être déterministes pour des entrées et une `semantic_version` identiques ; toute
modification sémantique doit incrémenter cette version afin de préserver la cohérence
des fingerprints et des checkpoints.

La sélection One-Shot / Map-Reduce utilise également une prévision de sortie :
One-Shot applique `single_shot_output_compression_divisor`, Map/Reduce applique
`expected_output_percent_of_input`, puis les deux estimations sont majorées par
`max_estimation_error_percent`. Chaque lot doit respecter à la fois les budgets
d'entrée et de sortie. Les ratios de capacité ne sont pas décoratifs :
`context_overhead_divisor` calcule la réserve technique de contexte ; les diviseurs
`single_shot_input_context_divisor`, `map_input_context_divisor` et
`reduce_input_context_divisor` plafonnent l'entrée de chaque étape (pour Map et
Reduce, le contenu de l'unité ; les instructions fixes de l'étape s'y ajoutent,
dans la limite du budget d'entrée One-Shot) ; les diviseurs
`single_shot_output_capacity_divisor`, `map_output_capacity_divisor` et
`reduce_output_capacity_divisor` plafonnent la sortie de chaque étape. Pour chaque
étape, le budget de sortie est le minimum entre le pourcentage configuré dans le
contrat du modèle et la capacité divisée par le ratio du profil. Lorsque le modèle
utilise une fenêtre partagée, le moteur borne également l'entrée après réservation
de la sortie et des coûts fixes déclarés dans `request_accounting`.

Une stratégie peut définir
`AiPromptTemplate.output_estimation_input` pour isoler le contenu significatif
pour la longueur de réponse ; ce champ ne modifie pas le prompt envoyé. À défaut,
le moteur estime depuis le `user_prompt` complet. Un pourcentage nul signifie que
la prévision Map/Reduce est explicitement désactivée dans le profil.

Avant le réseau, le moteur vérifie les capacités de sortie structurée du provider,
le mode effectif de la route primaire lorsqu'il est exposé, ainsi que toute limite
de contexte provider déclarée plus restrictive que le profil. Un adaptateur direct
expose son mode exact ; un routeur fallback expose celui de sa route primaire et
valide chaque route secondaire lors de sa construction. Les implémentations
personnalisées historiques peuvent laisser ce détail inconnu (`None`).

## Capacités et protocoles

`AiCapability` décrit la fonction du modèle (`text_generation`, `decision`,
`transcription`, `embeddings`). `ProviderKind` décrit le protocole de transport
(Anthropic, Gemini, OpenAI, Ollama, etc.). Un profil peut déclarer plusieurs capacités.
Les defaults sont résolus indépendamment par capacité.

### Contrats des adaptateurs structurés

| Profil | Endpoint construit | Mode par défaut | Modes déclarables |
|---|---|---|---|
| Anthropic | `POST /v1/messages` | `output_config.format` (`json_schema`) | `json_schema` |
| Gemini | `POST /v1beta/models/{model}:generateContent` | `responseMimeType` + `responseJsonSchema` | `json_schema`, `json_object` (`responseMimeType` seul) |
| OpenAI | `POST /v1/chat/completions` | `response_format` (`json_schema`) | `json_schema`, `json_object` |
| OpenAI-compatible | `POST /v1/chat/completions` | `response_format` (`json_object`) + schéma dans le prompt | `json_object`, `json_schema` si le serveur le confirme |
| Ollama | `POST /api/chat` | `format` avec le schéma JSON | schéma JSON, `json` |
| llama.cpp | `POST /v1/chat/completions` | `response_format` (`json_schema`) | `json_schema`, `json_object` |

Le champ de profil `structured_output_mode` accepte `protocol_default`,
`json_schema` ou `json_object`. `protocol_default` conserve le comportement
historique : JSON Schema natif pour les adaptateurs sauf OpenAI-compatible, qui
utilise JSON mode. Un override est propre au couple modèle/endpoint ; par
exemple, un endpoint OpenAI-compatible peut déclarer `json_schema` uniquement
si l'implémentation distante le prend réellement en charge. Anthropic rejette
`json_object`, qui n'est pas un mode exposé par son adaptateur. Par exemple :

```toml
# ai/providers.toml : les profils sont dans la table `providers`
[[providers.providers]]
id = "local-openai-compatible"
kind = "openai-compatible"
model = "mon-modele"
structured_output_mode = "json_schema"
```

Ce réglage doit refléter les capacités réellement activées sur l'endpoint distant ;
la présence du champ ne déclenche pas de sonde réseau. Le registre utilise le
schéma v3 ; les registres v1 et v2 sont migrés durablement à l'ouverture, et les
profils antérieurs sans ce champ conservent leur mode `protocol_default`.

JSON Schema impose une structure au niveau du modèle quand la version distante
le prend en charge ; JSON mode demande un objet JSON et conserve le schéma dans
le prompt. Dans les deux cas, la validation sémantique avant checkpoint reste
déléguée au hook `accept_stage_result` de la stratégie métier. Les limites de
contexte et de sortie restent déclarées sur le profil. Les six
adaptateurs actuels n'exposent pas le streaming.

Il n'existe pas d'API de négociation commune permettant de découvrir de manière
fiable les capacités propres à chaque modèle et serveur. `structured_output_mode`
est donc une déclaration explicite de configuration, pas un résultat de sondage.
Nemo ne rétrograde pas automatiquement vers un mode moins strict après une
erreur distante : le changement doit être explicite et il modifie la signature
de routage, donc les checkpoints dépendants de cette route.


### Segmentation Map et réponses tronquées

La stratégie métier fournit des unités Map sémantiques via `map_items` et peut
subdiviser une unité trop volumineuse via `split_oversized_item`. Ces méthodes
ne reçoivent ni provider, ni budget de tokens, ni détail du runtime. `AiExecutionEngine`
mesure lui-même les requêtes `build_map` complètes et groupe les unités selon les
budgets réels du profil.

Les identifiants des unités Map doivent être non vides et uniques dans toute
l'opération. Une subdivision doit produire au moins deux unités, avec de nouveaux
identifiants et un contenu (`payload` + `provenance`) sérialisé strictement plus
petit que celui du parent. Le moteur re-mesure ensuite les prompts ; il refuse
explicitement une subdivision qui ne progresse pas, plutôt que de risquer une
boucle sans fin.

Les adaptateurs ne convertissent plus une terminaison par limite de sortie en erreur
avant le moteur. Ils retournent le texte partiel éventuel, le corps HTTP brut, le
`finish_reason` et l'usage déclaré. Le moteur persiste ces données comme une tentative
échouée avant d'augmenter le budget de sortie ou de replanifier Reduce. Une troncature
n'est donc pas confondue avec un JSON malformé.

L'overlap est une donnée **sémantique**, pas une opération générique sur des tokens.
Quand une opération a besoin de contexte voisin, la stratégie l'inclut dans les
`AiWorkItem` qu'elle produit (payload ou provenance) et dans le prompt `build_map`.
Le moteur ne duplique pas arbitrairement les unités précédentes : il mesure le prompt
Map effectivement rendu, overlap compris, puis applique les budgets d'entrée et de
sortie. Aucun ratio d'overlap n'existe dans les profils : le Digest et les questions
sources construisent leur propre contexte de continuité lors d'une subdivision.

Réglages retirés car aucun calcul ne les lisait : `map_overlap_percent`,
`map_overlap_divisor`, `token_budget_ratios.output_escalation_multiplier` (le
multiplicateur actif est `model_contract.output_estimation.output_escalation_multiplier`)
et `request_accounting.multimodal_accounting`. Un `providers.toml` ou un
`defaults.json` qui les contient encore reste lisible : ces clés sont ignorées à la
lecture et le registre des profils est réécrit sans elles.

## Consommateurs

Hors de `nemo-ai`, aucune crate ne construit d'adaptateur, de route ni de runtime
fournisseur ; l'application refuse un fournisseur qui n'est pas une route `nemo-ai`.
Les consommateurs exécutent leurs opérations via `AiStructuredRoute::as_route`
puis `AiRoute::execute`, et `AiExecutionEngine::plan` fournit un plan à blanc
(mode, budgets, unités Map) sans appel fournisseur. La capacité
`transcription` a son propre contrat (`AudioTranscriber`,
`AudioTranscriptionRequest`, `AudioTranscriptionResponse`) et son point d'entrée
`AiEngine::transcribe` / `AiExecutionEngine::transcribe` (runtime, retries,
annulation et usage partagés) ; seul l'adaptateur Gemini (API Interactions) la
prend en charge. Aucun adaptateur `embeddings` n'est encore implémenté.

## Exécution budgétée et Reduce adaptatif

Le moteur autonome applique les budgets d'entrée et de sortie propres à chaque
étape. Le fan-in Reduce initial est calculé depuis les ratios du profil :

```text
(map_input_context_divisor × reduce_fan_in_multiplier)
/ (reduce_input_context_divisor × reduce_fan_in_divisor)
```

Il est borné à un minimum de deux enfants. Après les escalades de sortie prévues
par le profil, si une unité Reduce est encore tronquée, le moteur replanifie le
niveau avec un fan-in inférieur selon `reduce_group_shrink_percent`. Les
checkpoints réussis restent immuables et ne sont réutilisés que lorsque
l'empreinte des entrées du groupe est identique. Une paire encore tronquée
produit un échec explicite : le moteur générique ne peut pas subdiviser un
résultat métier sans demander à la stratégie de définir cette sémantique.

Cette politique appartient à `AiExecutionEngine` et s'applique aux stratégies
dont la consolidation est `AiReduction::Model` (le Digest). Les stratégies à
consolidation locale n'ont pas de Reduce IA.

À la création d'une opération, l'estimation de sortie est calibrée sur l'usage
observé (95e centile du rapport sortie/entrée des dernières tentatives du même
type d'opération et du même modèle, majoré de `reduce_group_shrink_percent` si
une consolidation a été tronquée). Le pourcentage est figé dans le manifeste
(`calibrated_output_percent`) : une reprise conserve les mêmes budgets.

## Persistance commune des opérations

`nemo-ai` possède seul les stores persistants des opérations :

| Store | Emplacement | Contenu |
|---|---|---|
| `AiRunStore` | `<vault>/ai/runs/<operation-id>/` | manifeste d'opération complète (empreinte, état, exécutions, rapport, résultat) |
| `AiCheckpointStore` | `<vault>/ai/checkpoints/<operation-id>/` | unités validées, immuables |
| `AiOperationStore` | `<vault>/operations/<call-id>/` | appels fournisseur, tentatives (`attempt-N/`) et réponses brutes, schéma JSON v3 |
| `ProviderRuntimeManager` | `<données utilisateur>/ai/runtime.sqlite3` | quotas, concurrence, cooldowns |
| `AiUsageStore` | `<données utilisateur>/ai/usage.sqlite3` | usage par tentative, tous vaults |

`nemo-app` ne maintient aucune copie de ces stores : il traduit seulement
`AiStorageError` vers ses propres erreurs. `nemo-ai` ne dépend donc pas du noyau
applicatif. Les anciens répertoires `vault/operations/<id>/checkpoints/` restent
lisibles et ignorés par la liste des opérations ; ils ne sont ni supprimés ni
migrés implicitement.

## Reprise, quotas, usage et événements

Garanties couvertes par les tests de `nemo-ai` :

- **Opérations complètes.** `AiRunStore` (`vault/ai/runs/<id>/`) conserve pour
  chaque opération son type, sa version, l'empreinte de ses entrées et de sa
  route, une clé métier facultative, son état, ses exécutions, son rapport et
  son résultat final. Sans identifiant, une opération terminée aux mêmes
  entrées est servie sans aucun appel (`reused_result`), une opération
  incomplète est reprise, et une clé métier facultative (`AiRunOptions::business_key`)
  relie les révisions successives d'une même source (seules les unités
  modifiées sont recalculées). Un recalcul complet n'a lieu que sur
  `AiRunPolicy::Recompute`.
- **Exclusivité.** Un verrou par opération (transaction SQLite exclusive,
  libérée si le processus meurt) empêche deux exécutions simultanées, dans le
  même processus ou entre processus (`AiError::OperationInProgress`).
- **Reprise sans rappel inutile.** `AiOperationStore::prepare_resume` classe un
  appel interrompu en `Validated`, `RawResponse` ou `NoResponse`. Un résultat
  validé ou une réponse brute déjà persistée (même non indexée dans le
  manifeste) est revalidé et checkpointé localement, sans appel fournisseur ;
  une réponse tronquée est rejouée avec un budget de sortie escaladé. Testé en
  One-Shot, sur un lot Map, un groupe Reduce et la racine Reduce.
- **Invalidation ciblée.** Les identifiants d'unités sont dérivés du contenu
  (`map-<16hex>`, `reduce-NNNN-<16hex>`). La signature de route ne contient que
  les paramètres qui changent le résultat : modifier quotas, retries, tarifs,
  timeout ou identifiants n'invalide aucun checkpoint.
- **Provenance réelle.** Après un fallback, checkpoints (avec appel, version de
  prompt, empreinte de schéma et usage), manifestes et rapport désignent la
  route qui a réellement répondu.
- **Profil.** `AiEngine` sélectionne le profil par défaut ou nommé ;
  `AiProfileAdjustment` ne permet d'ajuster que le modèle, la température et la
  calibration du profil primaire ; `AiRouteOverrides` applique température et
  timeout à toutes les routes (fallbacks compris) sans changer leur modèle, et
  `AiRouteRequest::use_fallbacks = false` limite la route au profil primaire.
- **Annulation.** `AiCancellation` est vérifiée avant chaque tentative, pendant
  une attente de quota et avant chaque retry. L'opération émet
  `operation_interrupted` et reste reprenable. Un appel HTTP déjà en vol n'est
  pas interrompu.
- **Runtime persistant.** Réservations RPM/TPM/journalières, concurrence et
  cooldowns sont stockés dans `user_data_directory()/ai/runtime.sqlite3` (WAL,
  transactions `IMMEDIATE`), partagés entre processus, Vaults et profils d'un
  même `quota_group` (limites identiques exigées). Testé avec plusieurs vrais
  processus. Les limites journalières (fenêtre glissante de 24 h) ne
  s'appliquent que si elles sont configurées. Une attente est annoncée
  (`quota_wait`) et bornée par `max_quota_wait_seconds`. Un Retry-After est
  toujours respecté : retry après le délai s'il est court, sinon bascule et
  cooldown. Les erreurs 401/403 ne déclenchent pas de cooldown. Si le registre
  persistant est indisponible, `AiEngine` refuse de démarrer.
- **Usage par tentative.** Chaque tentative HTTP envoyée produit une ligne
  `http_attempt` (entrée estimée, sortie réservée, stage, unit, numéro, code
  d'échec, attente, `finish_reason`). Le coût n'est calculé que depuis un
  `pricing` versionné ; sinon il reste inconnu. `AiUsageStore` filtre et agrège
  par période, profil, type de fournisseur, modèle, capacité, opération
  (`operation_id`) et jour ; c'est la source de `nemo ai usage`.
- **Identifiants manquants.** `LlmError::ProviderFallbackExhausted` liste les
  profils écartés faute d'identifiant (`missing_credential_profiles`), pour que
  l'interface propose la commande de configuration adaptée.
- **Événements versionnés.** `AiEvent` porte `schema_version`,
  `operation_type`, le numéro d'`execution` et une `sequence` qui repart à 1 à
  chaque exécution. Les noms sérialisés sont figés par test et les clients
  tolèrent les variantes inconnues.
- **Idempotence.** Aucun protocole pris en charge ne documente de clé
  d'idempotence ; aucun en-tête non documenté n'est envoyé. L'idempotence est
  garantie localement par le verrou et la reprise.

Limite acceptée : une tentative peut ne pas être comptée si le processus
s'arrête entre la persistance de la réponse brute et l'écriture de la ligne
d'usage (elle n'est jamais comptée deux fois).

## Vérification de l'autonomie

La frontière architecturale est contrôlée automatiquement par
`scripts/check-nemo-ai-architecture.sh`. Le contrôle parcourt le graphe Cargo
avec toutes les features, tous les types de dépendances et toutes les cibles,
n'autorise que les primitives `nemo-config`, `nemo-redact` et `nemo-vault` comme dépendances internes Nemo,
vérifie les sources Rust puis compile `nemo-ai` seul avec tous ses targets et
features. Toute nouvelle crate Nemo reste donc interdite par défaut.

Il est également inclus dans `scripts/verify.sh contracts` et donc dans les
vérifications `quality`, `ci` et `all`.
