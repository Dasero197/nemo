# Moteur IA `nemo-ai`

## À quoi sert le moteur

`nemo-ai` est le seul accès de Nemo aux fournisseurs IA. Il porte tout ce qui
relève de l'IA : configuration des profils (`ai/providers.toml`), sélection du
profil, construction des routes (fallbacks, retries, quotas, cooldowns),
budgets, choix One-Shot ou Map-Reduce, checkpoints, reprise, usage et
événements. L'ancienne crate `nemo-llm` est supprimée.

Chaque fonctionnalité IA de Nemo est une **opération** du moteur, décrite par
une stratégie métier (`AiOperationStrategy`) implémentée dans
`crates/nemo-app/src/service/*_strategy.rs` :

| Type d'opération | Stratégie | Déclenchée par | Consolidation (Reduce) |
|---|---|---|---|
| `digest` | `digest_strategy.rs` | `nemo digest run` / `resume` | par le modèle, sur plusieurs niveaux si nécessaire |
| `digest_source_questions` | `source_questions_strategy.rs` | chaque `nemo digest run` | locale et déterministe, sans appel IA |
| `digest_enrichment` | `enrichment_strategy.rs` | `nemo digest run --enrich` (ou default `digest.enrichment`) | locale et déterministe, sans appel IA |
| `question_drafts` | `question_drafts_strategy.rs` | `nemo questions generate` | locale et déterministe, sans appel IA |
| `topic_suggestions` | `topic_suggestions_strategy.rs` | `nemo topics suggest` | locale et déterministe, sans appel IA |

Une stratégie décrit uniquement la sémantique (prompts, unités de travail,
validation, assemblage). Elle ne connaît ni le fournisseur, ni les budgets, ni
les quotas : le moteur décide seul du mode d'exécution et du découpage. La
conception interne de la crate est décrite dans
[`crates/nemo-ai/README.md`](../crates/nemo-ai/README.md).

## Règle de relance : réutiliser, reprendre ou recalculer

Toutes les opérations suivent la même règle, appliquée par le moteur à partir
d'une **empreinte** : type d'opération, version sémantique de la stratégie,
entrées métier et signature de la route (profil, type de fournisseur, modèle
et paramètres qui changent le résultat).

| Situation au moment de la commande | Comportement |
|---|---|
| Une opération **terminée** existe avec la même empreinte | Le résultat existant est renvoyé (`reused_result` dans le rapport, `reused_existing` côté application). Aucun appel IA, rien n'est recalculé ni repersisté. |
| Une opération **incomplète** (échouée, interrompue) existe avec la même empreinte | Elle est reprise : les unités déjà validées (checkpoints) sont réutilisées, seules les autres sont rejouées. |
| Aucune opération avec cette empreinte | Nouvelle opération. |
| Option `--recompute` | Nouvelle opération complète, sans réutiliser ni checkpoint ni résultat antérieur. |

Le recalcul forcé s'obtient avec `nemo digest run --recompute`,
`nemo questions generate --recompute` ou `nemo topics suggest --recompute`.
Changer de profil ou de modèle change l'empreinte : l'opération est calculée à
nouveau. Changer seulement un quota, une politique de retry, un timeout ou un
tarif ne change pas l'empreinte.

Conséquences par fonctionnalité :

- **Digest** : `digest run` applique en plus un préflight métier (runs
  incomplets de la séance, abandon, reprise) ; voir
  [Budgets adaptatifs des digests](./digest-adaptive-budget.md#relancer-un-digest--réutilisation-reprise-recalcul).
  L'activation de l'enrichissement (`--enrich`) fait partie de l'empreinte.
- **Questions** : au recalcul, les énoncés déjà présents dans la banque du
  cours sont transmis au modèle pour éviter les doublons, et un énoncé déjà
  présent n'est pas recréé. Voir [Questions et quiz](./questions-and-quizzes.md).
- **Topics** : au recalcul, une proposition qui vise la même cible (même topic
  existant ou même libellé normalisé) qu'une suggestion encore en attente la
  remplace en place ; les nouvelles cibles sont ajoutées. Voir
  [Taxonomie des topics](./topics.md).

## Suivre et diagnostiquer les opérations

```bash
# Opérations du vault, les plus récentes d'abord (filtre facultatif par type)
nemo ai list
nemo ai list --type digest --limit 10

# État, rapport et unités validées (checkpoints) d'une opération
nemo ai show <operation-id>

# Consommation enregistrée (tous vaults), filtrée et regroupée
nemo ai usage --days 7 --by model
nemo ai usage --operation <operation-id>
nemo ai usage --type question_drafts --provider <profile-id> --by day
```

Cas d'usage :

- **Un run a échoué ou a été interrompu** : `nemo ai list` donne l'identifiant
  de l'opération, `nemo ai show <operation-id>` indique son état et les unités
  déjà validées. Relancer la même commande (ou `nemo digest resume <run-ref>`
  pour un digest) reprend depuis ces checkpoints.
- **Vérifier qu'une relance n'a rien coûté** : le rapport de l'opération et
  `nemo ai usage --operation <operation-id>` montrent qu'aucune nouvelle
  tentative HTTP n'a été enregistrée.
- **Suivre sa consommation** : `nemo ai usage --by profile|kind|model|capability|operation|day`
  agrège les tentatives sur tous les vaults de l'utilisateur.

`nemo digest runs list` et `nemo digest runs show <run-ref>` présentent les mêmes
informations du point de vue d'un run Digest.

## Mécanismes

### Budgets par étape

Les budgets One-Shot, Map et Reduce sont calculés à partir des capacités
déclarées du modèle, du contrat de contexte, des réserves et des ratios du
profil, par `ProviderProfile::token_budgets` :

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
rejetés par la validation du profil. Le moteur contrôle séparément le budget
d'entrée de chaque étape : un appel n'est pas accepté simplement parce qu'il
tient dans la fenêtre totale du modèle.

Avec les valeurs livrées dans `config/defaults.json` (bloc `ai`), un profil
déclarant un contexte de 1 048 576 tokens, une sortie maximale de 65 536
tokens et une fenêtre partagée produit les budgets suivants (sans coûts fixes
de requête ni réserves explicites ; valeurs affichées par
`nemo config providers inspect <profile-id>`) :

| Étape | Entrée | Sortie initiale |
|---|---:|---:|
| One-Shot | 110 899 | 27 852 |
| Map | 27 724 | 3 481 |
| Reduce | 221 798 | 13 926 |

La réserve technique de contexte vaut 4 096 tokens et le fan-in Reduce initial
vaut 8. Ce sont des résultats calculés à partir de la configuration, pas des
constantes embarquées dans le moteur.

### Choix One-Shot ou Map-Reduce

Le choix One-Shot tient compte des deux côtés de la requête : budget d'entrée
comptabilisé et estimation de sortie. La sortie One-Shot est estimée depuis le
contenu sémantique (ou `user_prompt` par défaut), divisé par
`single_shot_output_compression_divisor`, puis majoré de l'incertitude du modèle.
Pour Map et Reduce, le moteur utilise `expected_output_percent_of_input` et la
même marge d'incertitude. Un lot n'est accepté que si le prompt complet tient
dans son budget d'entrée et si sa sortie attendue tient dans son budget de sortie.

Une stratégie peut renseigner `AiPromptTemplate.output_estimation_input` pour
isoler le contenu qui détermine la taille de la réponse sans le dupliquer dans le
prompt. Ce champ ne modifie pas le prompt envoyé ; il sert uniquement à la
prévision. Une valeur explicite de pourcentage de sortie égale à zéro désactive
volontairement cette prévision Map/Reduce.

À la création d'une opération, le moteur calibre l'estimation de sortie sur
l'usage observé (95e centile du rapport sortie/entrée des 200 dernières
tentatives du même type d'opération, fournisseur et modèle, majoré de
`reduce_group_shrink_percent` si une consolidation a déjà été tronquée). Ce
pourcentage est figé dans le manifeste de l'opération
(`calibrated_output_percent`) : une reprise garde les mêmes budgets et les
mêmes requêtes. Sans mesure, aucune calibration n'est appliquée.

`AiExecutionEngine::plan` produit un plan à blanc avec le même code que
l'exécution (calibration, mode, unités Map), sans appel fournisseur ni
écriture. C'est ce qu'affichent `nemo digest plan` et `nemo digest estimate`.

### Segmentation Map

La stratégie fournit des unités Map sémantiques via `map_items` et peut
subdiviser une unité trop volumineuse via `split_oversized_item`. Le moteur
mesure lui-même les requêtes `build_map` complètes et groupe les unités selon
les budgets réels du profil. Une subdivision doit produire au moins deux unités,
avec de nouveaux identifiants et un contenu strictement plus petit ; le moteur
refuse une subdivision qui ne progresse pas plutôt que de boucler.

Le chevauchement (overlap) est une donnée **sémantique** : quand une opération
a besoin de contexte voisin, la stratégie l'inclut dans ses unités. Le Digest
et l'extraction des questions sources reprennent ainsi, lors d'une
subdivision, au plus un quart de la première moitié au début de la seconde.
Les profils n'ont donc aucun réglage d'overlap : les anciennes clés
`map_overlap_percent` et `map_overlap_divisor` sont ignorées à la lecture et
retirées du registre.

### Consolidation (Reduce)

- **Reduce par le modèle** (Digest). Le fan-in initial vaut
  `(map_input_context_divisor × reduce_fan_in_multiplier) / (reduce_input_context_divisor × reduce_fan_in_divisor)`,
  avec un minimum de deux enfants ; les groupes sont aussi contrôlés par le
  budget d'entrée Reduce effectif. Un groupe d'un seul enfant est transmis tel
  quel au niveau suivant, sans appel.
- **Reduce local** (questions sources, enrichissement, questions, topics). Les
  résultats Map sont fusionnés par la stratégie, de façon déterministe
  (concaténation, déduplication, renumérotation), sans aucun appel IA.

### Sortie tronquée et escalade

Les adaptateurs ne convertissent pas une terminaison par limite de sortie en
erreur : ils retournent le texte partiel éventuel, le corps brut, le
`finish_reason` et l'usage déclaré. Le moteur persiste la tentative comme
échouée, puis augmente `max_output_tokens` de manière monotone
(`model_contract.output_estimation.output_escalation_multiplier`, réglable avec
`nemo config providers set-budget-ratios --output-escalation-multiplier`), dans la
limite du profil et de la capacité réellement disponible.

Si une unité Reduce reste tronquée après cette escalade, le moteur réduit le
fan-in selon `reduce_group_shrink_percent` et replanifie le niveau. Les
checkpoints validés restent immuables et ne sont réutilisés que si leur
empreinte d'entrée correspond exactement au nouveau groupe. Le fan-in ne
descend jamais sous deux : si une paire reste tronquée, l'opération échoue
explicitement.

### Contrôles avant appel

Avant toute requête, le moteur vérifie que le provider annonce le JSON
structuré, que le mode exact de sa route primaire (lorsqu'il est exposé)
correspond au mode du profil et que sa fenêtre de contexte connue n'est pas
inférieure à celle du profil. Un routeur fallback valide chaque route
secondaire à sa construction. Une incompatibilité est rejetée avant l'appel
réseau.

## Persistance

| Donnée | Emplacement | Portée |
|---|---|---|
| Manifeste d'opération (`AiRunStore`) : type, version sémantique, empreinte, état, exécutions, rapport, résultat final, calibration | `<vault>/ai/runs/<operation-id>/` | vault |
| Checkpoints des unités validées | `<vault>/ai/checkpoints/<operation-id>/` | vault |
| Appels fournisseur et leurs tentatives (`attempt-N/`, réponse brute) | `<vault>/operations/<call-id>/` | vault |
| Quotas, concurrence et cooldowns | `<données utilisateur>/ai/runtime.sqlite3` | utilisateur, tous vaults |
| Usage par tentative | `<données utilisateur>/ai/usage.sqlite3` | utilisateur, tous vaults |
| Profils fournisseurs | `<configuration utilisateur>/ai/providers.toml` | utilisateur |

Les checkpoints de l'ancien emplacement `vault/operations/<run_id>/checkpoints/`
restent lisibles pour la compatibilité, mais ne sont plus mélangés à la liste
des opérations. Les artefacts métier (digest, suggestions, brouillons de
questions) restent écrits par `nemo-app` dans le vault, avec l'identifiant de
l'opération (`ai_operation_id`) dans leur manifeste.

## Garanties de reprise, quotas, usage et événements

Garanties couvertes par les tests de `nemo-ai` :

- **Opérations complètes.** Sans identifiant, une opération terminée aux mêmes
  entrées est servie sans appel (`reused_result`), une opération incomplète
  est reprise. Une clé métier facultative peut relier les révisions
  successives d'une même source (seules les unités modifiées sont
  recalculées) ; les opérations actuelles de Nemo n'en utilisent pas. Un
  recalcul complet n'a lieu que sur `AiRunPolicy::Recompute`.
- **Exclusivité.** Un verrou par opération (transaction SQLite exclusive,
  libérée si le processus meurt) empêche deux exécutions simultanées, dans le
  même processus ou entre processus (`AiError::OperationInProgress`).
- **Reprise sans rappel inutile.** À la reprise, un appel interrompu est classé
  en `Validated`, `RawResponse` ou `NoResponse`. Un résultat validé ou une
  réponse brute déjà persistée est revalidé et checkpointé localement, sans
  appel fournisseur ; une réponse tronquée est rejouée avec un budget de
  sortie escaladé. Ce mécanisme est interne au moteur ; il n'existe pas de
  commande dédiée.
- **Invalidation ciblée.** Les identifiants d'unités sont dérivés du contenu
  (`map-<16hex>`, `reduce-NNNN-<16hex>`). La signature de route ne contient que
  les paramètres qui changent le résultat : modifier quotas, retries, tarifs,
  timeout ou identifiants n'invalide aucun checkpoint.
- **Provenance réelle.** Après un fallback, checkpoints, manifestes et rapport
  désignent la route qui a réellement répondu.
- **Annulation.** `AiCancellation` est vérifiée avant chaque tentative, pendant
  une attente de quota et avant chaque retry. L'opération émet
  `operation_interrupted` et reste reprenable. Un appel HTTP déjà en vol n'est
  pas interrompu.
- **Runtime persistant.** Réservations RPM/TPM/journalières, concurrence et
  cooldowns sont partagés entre processus, vaults et profils d'un même
  `quota_group` (limites identiques exigées). Les limites journalières
  (fenêtre glissante de 24 h) ne s'appliquent que si elles sont configurées.
  Une attente est annoncée (`quota_wait`) et bornée par
  `max_quota_wait_seconds`. Un `Retry-After` est toujours respecté : retry
  après le délai s'il est court, sinon bascule et cooldown. Les erreurs
  401/403 ne déclenchent pas de cooldown. Si le registre persistant est
  indisponible, `AiEngine` refuse de démarrer.
- **Usage par tentative.** Chaque tentative HTTP envoyée produit une ligne
  `http_attempt` (entrée estimée, sortie réservée, étape, unité, numéro, code
  d'échec, attente, `finish_reason`). Le coût n'est calculé que depuis un
  `pricing` versionné déclaré dans le profil ; sinon il reste inconnu.
- **Événements versionnés.** `AiEvent` porte `schema_version`,
  `operation_type`, le numéro d'`execution` et une `sequence` qui repart à 1 à
  chaque exécution. Les clients tolèrent les variantes inconnues.
- **Idempotence.** Aucun protocole pris en charge ne documente de clé
  d'idempotence ; aucun en-tête non documenté n'est envoyé. L'idempotence est
  garantie localement par le verrou et la reprise.

Limite acceptée : une tentative peut ne pas être comptée si le processus
s'arrête entre la persistance de la réponse brute et l'écriture de la ligne
d'usage (elle n'est jamais comptée deux fois).

## Capacités et limites actuelles

- Le contrat de génération structurée prend en charge les capacités
  `text_generation` et `decision`. Les capacités `transcription` et
  `embeddings` sont déclarées, mais leurs adaptateurs ne sont pas implémentés ;
  le sous-système ASR reste séparé.
- Les adaptateurs ne fournissent pas de streaming, d'outils ni d'exécution
  multimodale générique.
- Le plan à blanc annonce exactement les unités Map ; les groupes Reduce
  dépendant des sorties Map réelles, il n'en donne qu'une estimation.
- Nemo ne déduit aucun quota ni tarif d'un fournisseur : RPM, TPM, limites
  journalières et `pricing` n'existent que s'ils sont configurés dans le
  profil.
