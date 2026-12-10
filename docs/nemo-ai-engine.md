# Nouveau moteur IA `nemo-ai`

## Statut d'intégration

`nemo-ai` est une infrastructure autonome construite en parallèle de `nemo-llm`.
Elle fournit des contrats de capacités, un registre de providers, des budgets,
un runtime, une exécution One-Shot/Map-Reduce, des opérations persistées, des
checkpoints et des événements. À ce stade, `nemo-app` et la CLI utilisent
encore les chemins historiques fondés sur `nemo-llm` : les comportements
décrits ici concernent le nouveau `AiExecutionEngine`, pas encore `nemo digest`.

## Budgets et planification Reduce

Les budgets One-Shot, Map et Reduce sont calculés à partir des capacités du
modèle, du contrat de contexte, des réserves et des ratios du profil. Le moteur
contrôle séparément le budget d'entrée de chaque étape ; un appel n'est pas
accepté simplement parce qu'il tient dans la fenêtre totale du modèle.

Le fan-in initial Reduce est calculé selon la formule suivante :

```text
(map_input_context_divisor × reduce_output_group_balance_divisor)
/ (reduce_input_context_divisor × reduce_fan_in_divisor)
```

Le résultat est borné à un minimum de deux enfants. Les groupes sont en outre
contrôlés par le budget d'entrée Reduce effectif.

## Application effective des ratios de budget

Les diviseurs enregistrés dans chaque profil sont appliqués par
`ProviderProfile::token_budgets` :

- la réserve technique de contexte vaut `max_context_tokens / context_overhead_divisor` ;
- chaque budget d'entrée est limité par la capacité d'entrée utilisable divisée
  par le diviseur propre à One-Shot, Map ou Reduce ;
- chaque budget de sortie est le minimum entre le pourcentage d'utilisation
  déclaré dans `model_contract.output_estimation` et la capacité de sortie
  utilisable divisée par le diviseur de l'étape ;
- pour un modèle à fenêtre partagée, le plafond d'entrée est aussi borné par le
  contexte restant après coûts de requête et sortie réservée ;
- les réserves `context_safety_reserve_tokens`,
  `output_safety_reserve_tokens` et les coûts de `request_accounting` sont
  soustraits avant l'allocation.

Les divisions sont entières et arrondies vers le bas ; les ratios nuls sont
rejetés par la validation du profil. Les estimations de sortie sont ensuite
comparées au budget de sortie actif avant de retenir un lot ou de choisir
One-Shot. Les champs historiques `map_overlap_divisor`, `map_overlap_percent`
et `token_budget_ratios.output_escalation_multiplier` restent lisibles pour la
compatibilité, mais ne pilotent pas le moteur générique : le chevauchement est
construit sémantiquement par la stratégie et le multiplicateur actif se trouve
dans `model_contract.output_estimation.output_escalation_multiplier`.

Avec les valeurs par défaut IA actuelles, un profil déclarant un contexte de
1 048 576 tokens, une sortie maximale de 65 536 tokens et une fenêtre partagée
produit les budgets suivants (sans coûts fixes de requête ni réserves explicites) :

| Étape | Entrée | Sortie initiale |
|---|---:|---:|
| One-Shot | 110 899 | 27 852 |
| Map | 27 724 | 3 481 |
| Reduce | 221 798 | 13 926 |

La réserve technique de contexte vaut 4 096 tokens et le fan-in Reduce initial
vaut 8 avec les ratios actuels. Ce sont des résultats calculés à partir de la
configuration, pas des constantes embarquées dans le moteur.

Le choix One-Shot tient compte des deux côtés de la requête : budget d'entrée
comptabilisé et estimation de sortie. La sortie One-Shot est estimée depuis le
contenu sémantique (ou `user_prompt` par défaut), divisé par
`single_shot_output_compression_divisor`, puis majoré de l'incertitude du modèle.
Pour Map et Reduce, le moteur utilise `expected_output_percent_of_input` et la
même marge d'incertitude. Un lot n'est accepté que si le prompt complet tient
dans son budget d'entrée et si sa sortie attendue tient dans son budget de sortie.

Une stratégie peut renseigner `AiPromptTemplate.output_estimation_input` pour
isoler le contenu qui détermine la taille de la réponse sans le dupliquer dans le
prompt. Ce champ ne remplace ni ne modifie le prompt envoyé ; il sert uniquement
à la prévision technique. En l'absence de valeur, le moteur estime depuis le
`user_prompt` rendu en entier. Une valeur explicite de pourcentage de sortie égale
à zéro désactive volontairement cette prévision Map/Reduce ; aucune limite
commerciale ou statistique fournisseur n'est inventée.

Avant toute requête, le moteur vérifie également que le provider construit
annonce bien JSON structuré, que le mode exact de sa route primaire (lorsqu'il
est exposé) correspond au mode du profil et que sa fenêtre de contexte connue
n'est pas inférieure à celle du profil. Un adaptateur direct expose son mode ;
un routeur fallback expose celui de sa route primaire et valide les routes
secondaires individuellement à leur construction. Une incompatibilité est
rejetée avant l'appel réseau.

Quand un fournisseur signale une sortie tronquée, le moteur augmente d'abord
`max_output_tokens` de manière monotone, en respectant le plafond du profil et
la capacité réellement disponible pour la requête. Chaque tentative reçoit son
propre artefact `request.json` et conserve son état et son erreur dans
l'historique d'opération.

Si une unité Reduce reste tronquée après épuisement de cette escalade, le moteur
réduit le fan-in selon `reduce_group_shrink_percent` et replanifie le niveau
entier. Les checkpoints déjà validés restent immuables ; ils ne sont réutilisés
que si leur empreinte d'entrée correspond exactement au nouveau groupe. Le
fan-in ne descend jamais sous deux : si une paire reste tronquée, l'opération
échoue explicitement au lieu d'entrer dans une boucle sans progrès.

## Persistance

Les opérations fournisseur et leurs tentatives sont stockées sous
`vault/operations/`. Les checkpoints du nouveau moteur disposent d'un espace
dédié sous `vault/ai/checkpoints/`. Les checkpoints de l'ancien emplacement
`vault/operations/<run_id>/checkpoints/` restent lisibles pour la compatibilité,
mais ne sont plus mélangés à la liste des opérations.

## Reprise, quotas, usage et événements

Garanties couvertes par les tests de `nemo-ai` :

- **Opérations complètes.** `AiRunStore` (`vault/ai/runs/<id>/`) conserve pour
  chaque opération son type, sa version, l'empreinte de ses entrées et de sa
  route, une clé métier facultative, son état, ses exécutions, son rapport et
  son résultat final. Sans identifiant, une opération terminée aux mêmes
  entrées est servie sans aucun appel (`reused_result`), une opération
  incomplète est reprise, et une clé métier relie les révisions successives
  d'une même source (seules les unités modifiées sont recalculées). Un
  recalcul complet n'a lieu que sur `AiRunPolicy::Recompute`.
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
  calibration.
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
  (`operation_id`) et jour.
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

## Capacités et limites actuelles

Le contrat de génération structurée prend actuellement en charge les capacités
`text_generation` et `decision`. Les capacités `transcription` et `embeddings`
sont déclarées, mais leurs adaptateurs spécialisés ne sont pas implémentés.
Le sous-système ASR reste séparé. Les adaptateurs actuels ne fournissent pas
encore de streaming, d'outils ou d'exécution multimodale générique.

Avant le rebranchement des consommateurs, il reste à unifier la configuration
des providers et le contrat historique de récupération des opérations. Cette
phase de coexistence doit être conservée jusqu'à ce que la parité métier et la
compatibilité des données soient vérifiées.

## Segmentation Map et conservation des troncatures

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
échouée avant d'augmenter le budget de sortie ou de replanifier Reduce.

L'overlap est une donnée **sémantique**, pas une opération générique sur des tokens.
Quand une opération a besoin de contexte voisin, la stratégie l'inclut dans les
`AiWorkItem` qu'elle produit (payload ou provenance) et dans le prompt `build_map`.
Le moteur ne duplique pas arbitrairement les unités précédentes : il mesure le prompt
Map effectivement rendu, overlap compris, puis applique les budgets d'entrée et de
sortie. Les anciens réglages `map_overlap_percent` et `map_overlap_divisor` restent
lus/sérialisés pour préserver les profils historiques pendant la coexistence avec
`nemo-llm`, mais ils ne pilotent pas `AiExecutionEngine` et ne sont pas exposés comme
un budget actif. Ils ne seront retirés qu'avec une migration de configuration dédiée.
