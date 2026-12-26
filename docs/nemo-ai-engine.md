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

## Architecture et parcours d'une opération

### Qui fait quoi

```text
nemo-cli ──▶ nemo-app ───────────────────────────────▶ nemo-ai
 (commande)   stratégie métier                         moteur
              *_strategy.rs                            ─ profils et routes (providers, fallbacks)
              ─ quoi demander (prompts, schéma)        ─ budgets, choix One-Shot / Map-Reduce
              ─ unités de travail (map_items)          ─ regroupement et découpage des unités
              ─ validation de chaque réponse           ─ appels, retries, quotas, cooldowns
              ─ assemblage final (finalize)            ─ checkpoints, reprise, usage, événements
```

`nemo-ai` ne dépend que des primitives `nemo-config`, `nemo-fs`, `nemo-redact` et `nemo-vault`. Il ne connaît ni les
cours, ni les digests, ni les questions. `scripts/check-nemo-ai-architecture.sh`
le vérifie à chaque `verify.sh`.

### Parcours d'un `nemo digest run`

1. **Préparation (nemo-app).** Le paquet préparé est chargé et la stratégie
   `digest` est construite avec les options (niveau de détail, consigne,
   enrichissement).
2. **Empreinte et règle de relance.** Le moteur calcule l'empreinte des
   entrées (type, version sémantique, contenu, profil, options) :
   - opération terminée → résultat réutilisé ;
   - opération incomplète → reprise ;
   - `--recompute` → recalcul.
3. **Planification.** Le moteur calcule les budgets du profil, puis essaie le
   One-Shot : le prompt complet et la sortie estimée doivent tenir. Sinon, il
   passe en Map-Reduce.
4. **Regroupement Map.** Les unités de `map_items` sont regroupées tant que
   chaque lot tient. Une unité trop grande à elle seule est confiée à
   `split_oversized_item`, qui la coupe en deux à une frontière sémantique. Le
   découpage doit progresser, sinon le moteur s'arrête au lieu de boucler.
5. **Appels.** Pour chaque lot, la route fournisseur s'applique (profil puis
   fallbacks, retries et quotas). `accept_stage_result` valide chaque réponse,
   qui est enregistrée comme checkpoint avant de passer à la suite. Une sortie
   tronquée relance l'unité avec un budget de sortie augmenté ; pour un Reduce,
   le groupe est ensuite réduit. Une unité Map ou One-Shot encore tronquée au
   plafond fait échouer l'opération.
6. **Consolidation.** Les résultats Map sont regroupés par Reduce, sur
   plusieurs niveaux si besoin : par le modèle pour le digest, localement et
   sans appel pour les autres opérations.
7. **Finalisation.** `finalize` assemble le résultat métier, et nemo-app le
   persiste (run digest, revue). L'usage réel est enregistré pour calibrer les
   estimations suivantes.

`nemo digest plan` exécute les étapes 2 à 4 à blanc : il prend les mêmes
décisions, sans appel ni écriture. C'est le premier outil de diagnostic quand
un run échoue.

### Carte des modules (`crates/nemo-ai/src`)

| Module | Rôle |
|---|---|
| `engine.rs` | Point d'entrée `AiEngine` : profil, route et exécution d'une opération |
| `execution.rs`, `execution/{planning,packing,estimation,output_budget,call,reduce}.rs` | Planification, regroupement Map, découpage, Reduce, escalade de sortie, plan à blanc |
| `providers/` | Profils (`ai/providers.toml`), contrat modèle, calcul des budgets |
| `adapters/` | Un adaptateur par protocole fournisseur (Anthropic, Gemini, OpenAI, Ollama…) |
| `adaptive.rs` | Comptage des jetons (tokenizers locaux ou estimation) |
| `fallback.rs`, `retry.rs`, `runtime.rs` | Routes de secours, nouvelles tentatives, quotas et cooldowns partagés |
| `checkpoints.rs`, `operations.rs`, `runs.rs` | Persistance des opérations, unités validées et reprise |
| `usage.rs` | Journal d'usage (tous vaults) et calibration de sortie |
| `events.rs`, `cancellation.rs` | Événements de progression et annulation coopérative |
| `security.rs`, `errors.rs`, `outcome.rs` | Secrets hors des erreurs, classification des erreurs et issues métier du modèle |

### Pourquoi ces choix

- **Un seul moteur pour toutes les opérations IA.** Avant, chaque
  fonctionnalité avait son propre pipeline : la reprise, les quotas et les
  budgets divergeaient. Une fonctionnalité nouvelle n'écrit plus qu'une
  stratégie, et hérite de la reprise, des fallbacks et de l'usage.
- **La stratégie ne voit ni fournisseur ni budget.** La même stratégie marche
  avec un modèle local de 8 k jetons comme avec un modèle d'un million :
  seul le moteur s'adapte. Le métier reste testable sans réseau.
- **Des budgets par étape, pas seulement la fenêtre totale.** Un prompt qui
  tient dans la fenêtre peut quand même produire une réponse médiocre ou
  tronquée. Les diviseurs gardent chaque appel dans une taille où le modèle
  reste fiable, et laissent de la place à la sortie.
- **Le budget Map ou Reduce dimensionne le contenu.** Les instructions fixes
  (prompt système, schéma) sont payées par chaque unité, quelle que soit sa
  taille. Elles s'ajoutent donc au budget, sinon des instructions longues
  rendraient tout découpage impossible.
- **Des checkpoints par unité et une empreinte des entrées.** Un échec (quota,
  réseau, Ctrl+C) ne coûte que l'unité en cours. Relancer la même commande
  reprend ou réutilise, sans repayer les appels réussis.
- **Le découpage doit progresser.** Une subdivision qui ne réduit pas le
  contenu est refusée. Le moteur échoue avec un message, au lieu de boucler
  ou de consommer du quota.
- **Un plan à blanc identique à l'exécution.** `digest plan` utilise exactement
  les mêmes fonctions que `digest run`. Ce que montre le plan est donc ce que
  fera le run.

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
tarif ne change pas l'empreinte. Les limites du modèle déclarées sur le profil
(`nemo config providers set-model-limits`) ne sont pas dans l'empreinte, mais
elles fixent le découpage en unités : une reprise lancée après les avoir
changées retrouve l'opération sans pouvoir réutiliser aucune étape validée, et
rejoue tout. `nemo digest resume` le dit (« étapes rejouées »).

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

Pendant l'exécution, la ligne de progression du terminal affiche :

- au début de chaque étape, son nombre d'unités : « Étape Map — 10 unité(s) à
  traiter ». Pour le Reduce, ce nombre est annoncé dès que les groupes d'un
  niveau sont formés ;
- pour chaque appel, son rang et une barre : « Map : appel au fournisseur
  (unité 4/10) [30 %] ». Une unité reprise depuis un checkpoint est signalée
  comme réutilisée ;
- les attentes de quota et les nouvelles tentatives, en durée lisible :
  « attente imposée par la limite `rpm` (12 s) » ;
- un minuteur : durée de l'étape, puis durée totale (« 1 min 05 s (total
  4 min 10 s) »).

Les mêmes événements sont émis en NDJSON avec `--json`.

Cas d'usage :

- **Un run a échoué ou a été interrompu** : `nemo ai list` donne l'identifiant
  de l'opération, `nemo ai show <operation-id>` indique son état et les unités
  déjà validées. Relancer la même commande (ou `nemo digest resume <run-ref>`
  pour un digest) reprend depuis ces checkpoints.
- **Vérifier qu'une relance n'a rien coûté** : le rapport de l'opération et
  `nemo ai usage --operation <operation-id>` montrent qu'aucune nouvelle
  tentative HTTP n'a été enregistrée.
- **Suivre sa consommation** : `nemo ai usage --by profile|kind|model|capability|operation|day`
  agrège les tentatives sur tous les vaults de l'utilisateur ; `day` compte les
  jours UTC et `operation` regroupe par type d'opération. Le coût n'apparaît que
  pour un profil dont le tarif est déclaré (`nemo config providers set-pricing`).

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

Une unité que la stratégie ne sait pas subdiviser (par exemple un élément de
digest passé à la génération de questions) et qui dépasse le budget Map
nominal passe **seule** dans une unité, si la fenêtre sûre du modèle la
contient : entrée sûre, et sortie jusqu'au plafond d'escalade. L'opération
n'échoue avec `cannot_reduce` que si l'unité dépasse même cette fenêtre.

Le chevauchement (overlap) est une donnée **sémantique** : quand une opération
a besoin de contexte voisin, la stratégie l'inclut dans ses unités. Le Digest
et l'extraction des questions sources reprennent ainsi, lors d'une
subdivision, au plus un quart de la première moitié au début de la seconde.
Les profils n'ont donc aucun réglage d'overlap : les anciennes clés
`map_overlap_percent` et `map_overlap_divisor` sont ignorées à la lecture et
retirées du registre.

Le budget d'entrée Map (`map_input_context_divisor`) dimensionne le
**contenu** de chaque unité, c'est-à-dire son prompt utilisateur. Les
instructions fixes de l'étape (prompt système, schéma de réponse, enveloppe)
sont payées par chaque unité quelle que soit sa taille. Elles s'ajoutent donc
au budget, sans dépasser le budget One-Shot, ou la fenêtre d'entrée sûre du
modèle quand les instructions fixes l'exigent. Il en va de même pour le
budget Reduce. Sans cette règle, des instructions plus longues que le budget
Map rendraient toute unité impossible, même réduite à quelques mots.
`nemo digest plan` affiche la taille de contenu par unité.

Avant de planifier, le moteur refuse la fenêtre qui ne laisse pas de place utile
au contenu : la place restante d'une unité vide (budget d'entrée de l'unité
moins les instructions fixes) doit atteindre au moins
`max(budget d'entrée Map / 4, 128)` jetons. Sinon l'opération échoue avec
« la fenêtre du modèle `X` est trop petite pour cette opération : les consignes
fixes… », quelle que soit la taille des éléments, y compris
quand toutes les sources sont courtes ; le message donne la taille des
instructions fixes et, quand un regroupement d'essai en trouve une, une fenêtre
vérifiée pour ce contenu (pas forcément la plus petite : le test n'est pas
monotone en la fenêtre), sinon aucun nombre ; il nomme
`nemo config providers set-model-limits` et l'option `--provider`. Le moteur ne
construit aucune commande à l'exécution : le message garde un `N` à remplacer
par la valeur qu'il annonce, et `<profil>` à remplacer par le profil cité. Un
élément déjà au plus petit découpage qui ne tient pas reçoit le même message dès
qu'une fenêtre plus grande le contient (fenêtres de 9 000 à 14 000 jetons), au
lieu de « stratégie IA invalide ».

Quand la fenêtre suffit mais que la **capacité de sortie** déclarée du profil est
trop basse (budget de sortie d'une unité Map trop petit pour la réponse
attendue, même sur le plus petit morceau de contenu), le moteur ne blâme pas la
fenêtre : il refuse avec « la capacité de sortie déclarée du modèle `X` … est
trop petite pour cette opération », donne une capacité vérifiée par un
regroupement d'essai (« Une capacité de sortie de N jetons suffit ») et nomme
`nemo config providers set-model-limits <profil> --max-output-capacity-tokens N`.
`nemo digest run` planifie avant de créer la tâche : un plan impossible ne
laisse aucun run listé comme reprenable.

Ce seuil ne borne pas le coût. Chaque unité repaie les instructions fixes (le
prompt Digest compte environ 3 800 jetons) : une fenêtre qui passe le seuil de
justesse peut encore produire beaucoup d'unités pour une source modeste, soit
autant d'appels et de jetons d'entrée répétés. C'est la charge, mesurée avant
tout appel, qui le borne : `nemo digest plan` et `nemo digest estimate` la
montrent (ligne « Charge »), `nemo digest run` et `nemo digest resume` avertissent
à partir de 40 appels ou 8 × la taille des sources et demandent ton accord à
partir de 500 appels ou 20 × (`--yes` hors terminal). Le tableau mesuré et les
règles sont dans [Budgets adaptatifs](./digest-adaptive-budget.md#charge-dun-digest).
`nemo compact run` ne demande pas de confirmation, et ces commandes ne
s'appliquent pas à lui : il fait environ un appel par 300 jetons de source avec
une grande fenêtre, davantage avec une petite (voir `docs/source-compaction.md`).

### Consolidation (Reduce)

- **Reduce par le modèle** (Digest). Le fan-in initial vaut
  `(map_input_context_divisor × reduce_fan_in_multiplier) / (reduce_input_context_divisor × reduce_fan_in_divisor)`,
  avec un minimum de deux enfants ; les groupes sont aussi contrôlés par le
  budget d'entrée Reduce effectif. Un groupe d'un seul enfant est transmis tel
  quel au niveau suivant, sans appel.
  - En niveau de détail élevé, une synthèse Reduce compresse peu : 20 000
    jetons en entrée peuvent en donner 15 000. Deux synthèses du niveau
    suivant peuvent alors dépasser ensemble le budget Reduce nominal
    (`reduce_input_context_divisor`), voire une seule. La sortie attendue
    (estimée avec la calibration des appels récents) dépasse aussi le budget
    de sortie Reduce nominal.
  - Dans ce cas, le niveau est replanifié dans la **fenêtre sûre du modèle**,
    qui reste la vraie limite :
    - en entrée : `max_input_tokens` × `context_utilization_percent`, moins
      `context_safety_reserve_tokens` ;
    - en sortie : la sortie sûre du modèle, plafond que l'escalade de sortie
      atteint de toute façon à l'exécution.
  - L'opération n'échoue avec `cannot_reduce` que si même cette fenêtre ne
    peut pas contenir deux résultats.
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

**Budget de sortie appris.** Un modèle qui raisonne avant de répondre (Gemini
thinking, modèles de raisonnement OpenAI) consomme `max_output_tokens` avec ses
jetons de raisonnement. La réservation initiale, estimée sur la seule réponse
visible, serait alors tronquée puis doublée à chaque unité, ce qui coûte deux à
trois requêtes par unité. Le moteur retient donc ce qu'a réellement consommé
chaque unité réussie (réponse + raisonnement, marge de 25 %), par classe
d'étape (`map`, `reduce`, `one_shot`). Les unités suivantes de l'opération
démarrent à ce niveau, sans dépasser le plafond d'escalade. Ce budget ne baisse
jamais en cours d'opération, et les empreintes de requête ne changent pas : les
checkpoints restent réutilisables. À la reprise d'une opération, le moteur
repart de l'usage enregistré dans les checkpoints déjà validés (même version
sémantique) : la première unité rejouée n'est pas tronquée à nouveau.

Si une unité Reduce reste tronquée après cette escalade, le moteur réduit le
fan-in selon `reduce_group_shrink_percent` et replanifie le niveau. Le fan-in
retenu est enregistré à la racine du dossier de checkpoints de l'opération : une
reprise repart de lui et ne renvoie pas les groupes déjà tronqués. Les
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
  recalcul complet n'a lieu que sur `AiRunPolicy::Recompute`, qui crée toujours
  une nouvelle opération, ou sur `AiRunPolicy::RecomputeOrResume`, qui reprend
  d'abord l'opération incomplète de mêmes entrées (la compaction des sources
  l'utilise pour `--recompute`, afin qu'une relance ne repaie pas le travail
  déjà fait).
- **Exclusivité.** Un verrou par opération (transaction SQLite exclusive,
  libérée si le processus meurt) empêche deux exécutions simultanées, dans le
  même processus ou entre processus (`AiError::OperationInProgress`). Sans
  identifiant fourni, l'identité de l'opération (type et clé métier, ou type et
  entrées) est réservée de la même façon (`<vault>/ai/claims/`) avant de choisir
  l'identifiant : deux lancements simultanés d'une opération encore inexistante
  ne paient pas deux fois.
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
  après le délai s'il est court, sinon bascule et cooldown.
  - Sans en-tête, le délai conseillé dans le corps d'un 429 est utilisé
    (Gemini : `RetryInfo.retryDelay`).
  - Un 429 qui signale un **quota journalier** n'est pas réessayé : Gemini le
    signale par un `quotaId` en `…PerDay…`, OpenAI et Groq par « requests per
    day » ou « RPD » dans le message ; les autres fournisseurs sont reconnus par
    « daily » ou « per day », y compris dans un corps en texte brut. Le profil est mis en pause une heure (cooldown partagé
    entre processus), et la chaîne passe aussitôt au profil de secours. Sans
    cette pause, chaque unité dépenserait trois tentatives inutiles.
  - Le corps de la réponse d'erreur n'est jamais conservé : seuls ces deux
    signaux en sont extraits.
  - Si tu connais la limite journalière de ton compte, déclare-la
    (`nemo config providers set-runtime <profil> --rpd <n>`) : Nemo répartira la
    charge sans attendre un 429. Déclare aussi le moment de la remise à zéro
    du fournisseur (`--daily-reset-timezone <fuseau> --daily-reset-time
    HH:MM`, par exemple `America/Los_Angeles` à `00:00` pour Gemini). Sinon,
    Nemo compte sur 24 h glissantes et peut ignorer un modèle déjà redevenu
    disponible.
  Les erreurs
  401/403 ne déclenchent pas de cooldown. Si le registre persistant est
  indisponible, `AiEngine` refuse de démarrer.
  - Le profil principal d'une chaîne attend un cooldown d'au plus
    `PRIMARY_COOLDOWN_WAIT` (60 s, `CooldownMode::WaitUpTo`) avant de basculer.
    Les routes intermédiaires échouent aussitôt (`Fail`), la dernière attend
    (`Wait`).
  - `FallbackNotice.paused_for_ms` porte la durée pendant laquelle la route
    abandonnée reste écartée ; l'événement `fallback_switched` la publie dans
    `retry_after_ms`.
  - `AiEngine::active_cooldowns` et `AiEngine::clear_cooldowns` exposent les
    pauses actives (avec les profils de chaque `quota_group`) et les lèvent
    sans toucher aux compteurs de quota (`nemo ai cooldowns`).
- **Usage par tentative.** Chaque tentative HTTP envoyée produit une ligne
  `http_attempt` (entrée estimée, sortie réservée, étape, unité, numéro, code
  d'échec, attente, `finish_reason`). Le coût n'est calculé que depuis un
  `pricing` versionné déclaré dans le profil (`nemo config providers set-pricing`) ;
  sinon il reste inconnu.
- **Événements versionnés.** `AiEvent` porte `schema_version`,
  `operation_type`, le numéro d'`execution` et une `sequence` qui repart à 1 à
  chaque exécution. Les clients tolèrent les variantes inconnues.
- **Idempotence.** Aucun protocole pris en charge ne documente de clé
  d'idempotence ; aucun en-tête non documenté n'est envoyé. L'idempotence est
  garantie localement par le verrou et la reprise.

Limite acceptée : pour une tentative HTTP, la ligne d'usage est écrite à la fin
de l'appel, avant la persistance de la réponse brute. Si le processus s'arrête
entre les deux, la réponse est perdue : la reprise rappelle le fournisseur, et
les deux appels réels sont comptés.

## Transcription audio distante

La capacité `transcription` dispose d'un contrat propre, indépendant du
fournisseur : `AudioTranscriptionRequest` (modèle, audio et type MIME, langues
BCP 47, vocabulaire, horodatage par mot) et `AudioTranscriptionResponse` (texte,
mots horodatés en millisecondes, langue détectée, usage). Un adaptateur
implémente le trait `AudioTranscriber` ; un protocole sans transcription répond
par une erreur explicite (`Unsupported`), et `AiEngine::transcribe` refuse un tel
profil avant tout appel réseau (`Configuration`).

- **Profil.** Un profil déclare la capacité `transcription` dans
  `capabilities` ; le profil utilisé est celui désigné explicitement, sinon le
  défaut de la capacité (`default_providers.transcription`), sinon l'unique
  profil compatible. La génération structurée continue de refuser cette
  capacité.
- **Gemini.** Seul protocole pris en charge : API Interactions
  (`POST {base_url}/interactions`, clé dans l'en-tête `x-goog-api-key`), audio
  envoyé en ligne en base64 (champ `data`), mode `verbatim`, horodatage
  `word` lorsqu'il est demandé, `language_codes` et `custom_vocabulary`
  (1 000 termes au plus), `store: false`. Une requête dépassant 100 Mo
  (base64 compris) est refusée localement ; l'envoi par l'API Files n'est pas
  implémenté.
- **Runtime.** `AiExecutionEngine::transcribe` réserve chaque tentative auprès
  du runtime partagé (RPM, RPD, concurrence, cooldowns ; un cooldown actif est
  attendu, faute de route fallback), rejoue les seules erreurs transitoires selon
  la `retry_policy` du profil et vérifie l'annulation avant chaque tentative et
  pendant les attentes. Le coût en tokens de l'audio n'étant pas connu à
  l'avance, aucune réservation TPM n'est faite a priori ; les tokens déclarés
  par le fournisseur sont ensuite comptés dans les fenêtres.
- **Usage.** Chaque tentative HTTP produit une ligne `http_attempt` de type
  d'opération `audio_transcription` (capacité `transcription`, étape
  `transcription`), avec la taille de l'audio (`input_audio_bytes`) et sa durée
  (`input_audio_ms`) lorsque l'appelant la fournit. L'estimation d'entrée en
  tokens vaut zéro ; les tokens rapportés et le coût (si un `pricing` est
  configuré) sont renseignés comme pour les autres opérations.
- **Timeout.** Une transcription longue est un appel unique : le
  `timeout_seconds` du profil (1 800 s au plus) doit couvrir sa durée.

## Capacités et limites actuelles

- Le contrat de génération structurée prend en charge les capacités
  `text_generation` et `decision`. La capacité `transcription` passe par son
  propre contrat (voir ci-dessus, Gemini uniquement, sans fallback). La
  capacité `embeddings` est déclarée, mais aucun adaptateur n'est implémenté.
- Les adaptateurs ne fournissent pas de streaming, d'outils ni d'exécution
  multimodale générique.
- Le plan à blanc annonce exactement les unités Map ; les groupes Reduce
  dépendant des sorties Map réelles, il n'en donne qu'une estimation.
- Nemo ne déduit aucun quota ni tarif d'un fournisseur : RPM, TPM, limites
  journalières et `pricing` n'existent que s'ils sont configurés dans le
  profil.
