# Nemo — Plan d’implémentation et d’audit de `nemo-ai`

*Synthèse de la conversation des 8 et 9 décembre 2026. Référence : dépôt `Dasero197/nemo`, branche `main`, commit `abd315e` · archive `nemo-code-docs_20261208_081439.tar.gz` · workspace `0.4.0`.*

## 0. Comment utiliser ce document

Ce plan sert à trois choses : **implémenter** la crate `nemo-ai`, **rebrancher** les fonctionnalités métier puis **nettoyer** les anciennes implémentations, et **auditer** une crate `nemo-ai` existante pour vérifier qu’elle est conforme (la partie 6 est utilisable seule).

Il ne retient que ce qui a été validé explicitement dans la conversation, puis ce qui a été implémenté ensuite. Les idées discutées sans être retenues sont regroupées en 2.7 et dans la partie 7.

Statuts utilisés :

- **\[Validé\]** : décision que tu as confirmée.
- **\[Implémenté\]** : livré dans les patchs de phase 1 et passé au vert chez toi (62 tests `nemo-ai`, Clippy strict, `verify.sh`).
- **\[Partiel\]** : livré, mais incomplet de l’aveu même des patchs.
- **\[À faire\]** : validé, pas encore construit.
- **\[À confirmer\]** : recommandé dans la conversation, sans réponse explicite de ta part.

**Limite à garder en tête.** Les statuts « Implémenté » et « Partiel » viennent des comptes rendus des patchs et de tes sorties de terminal. Le code du commit poussé n’a pas été relu pour rédiger ce plan. Les confirmer est le travail de la partie 6.

## 1. Contexte : pourquoi cette refonte

### 1.1 Objectif de fond

Nemo doit préserver systématiquement le travail déjà effectué, maîtriser ses consommations IA et ne jamais relancer du calcul coûteux sans raison ou sans accord de l’utilisateur. Relancer une commande ne doit plus signifier refaire un travail déjà payé.

### 1.2 Motivation architecturale

Les décisions liées à l’IA étaient réparties en petites décisions dans plusieurs crates. Ta préférence : quand un type de fonctionnalité accumule des responsabilités, on le centralise dans une seule crate structurée. Les autres crates en dépendent et dérivent leurs cas spécifiques des mêmes primitives standard. Ce que tu cherches : un meilleur contrôle, savoir d’où vient la logique qui traite quoi, standardiser au lieu de traiter au cas par cas.

### 1.3 Besoin d’origine : des types de providers

Jusqu’ici tous les providers étaient simplement enregistrés, sans notion de fonction. Tu veux des types, chacun avec son provider par défaut :

- **génération de texte** (LLM), déjà supportée ;
- **décisionnel** : décider si la réponse d’un utilisateur à une question ouverte est juste, à partir de la réponse officielle et de la réponse donnée ;
- **transcription** : modèles d’IA par API, y compris temps réel, utilisables à la place des engines locaux ;
- d’autres types utilisables de façon générale dans Nemo.

### 1.4 Constat sur l’état de référence (`abd315e`)

| Domaine | Constat | Conséquence |
| --- | --- | --- |
| Providers | `ProviderKind` (Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama, llama.cpp) décrit le protocole technique, pas la fonction. `ProviderRegistry` n’a qu’un seul `default_provider`. Digest, Topics et Questions partagent `digest.provider`. | Impossible de demander un provider réservé à l’évaluation ou de garantir la compatibilité fonction/provider. |
| Runtime | `ProviderRuntimeManager` gère RPM, TPM, concurrence, cooldown et retries, mais en mémoire seulement. Pas de quotas journaliers. Topics appelle son provider sans le wrapper de runtime. Le cooldown sort en erreur `ProviderCoolingDown`, sans file d’attente commune. | Compteurs perdus au redémarrage, limites contournables. |
| Usage | `AiOperationStore` (`nemo-app/src/ai_operations.rs`) sauvegarde opérations, requêtes, réponses, tentatives et états, mais n’est pas un catalogue exhaustif (tokens, attente, durée, résultat, coût). | Statistiques d’usage partielles, propres au Digest. |
| `digest prepare` | `Uuid::now_v7()` génère un nouveau `packet_id` à chaque préparation. | Deux préparations identiques produisent deux paquets. |
| `digest run` / `resume` | Nouveau job sans contrôle d’un run terminé aux mêmes entrées. `digest resume` refuse les runs One-Shot. | Recalcul silencieux, reprise dépendante du mode. |
| Pipeline Digest | Génération principale, extraction des questions sources, enrichissement, finalisation. Seul le Map/Reduce a de vrais checkpoints. Un échec aux étapes 2 ou 3 termine le job. | Une reprise peut refaire du travail déjà fait. |
| Questions sources | Une requête par chunk. Constantes codées : `SOURCE_QUESTION_SCAN_PAGE_SIZE = 500`, `SOURCE_QUESTION_MAX_REQUESTS = 10_000`, `SOURCE_QUESTION_OUTPUT_BUDGET_CAP = 1_024`. | Nombre d’appels proportionnel aux pages ou segments. |
| Génération de questions | Requête groupée, mais échec si le contexte dépasse le budget. | Pas de découpage en lots. |
| Topics | Requête monolithique sur tout le paquet, échec si dépassement. | Pas de génération progressive. |
| Enrichissement | Déclenché par `requests_explicit_enrichment`, une liste de formulations françaises. Pas de lots. Plafond de sortie fixé à 2 048 tokens. | Détection fragile, pas de checkpoints. |
| Quiz | Correction déterministe (`nemo-quiz/src/quiz/grading.rs`) pour QCM et vrai/faux. Aucune correction sémantique, alors que le schéma accepte déjà `open_question`. | Le provider décisionnel n’a pas encore de consommateur. |
| Transcription | `TranscriptionEngine` séparé (Faster-Whisper, Whisper.cpp), préférences ASR, réparation, quarantaine, édition. | Fonctionne : ne pas y toucher maintenant. |
| CLI | `crates/nemo-cli/src/cli/dispatch/digest.rs` construit les providers avant d’appeler l’application. | Responsabilité qui n’est pas celle de la CLI. |

## 2. Principes et règles non négociables

### 2.1 Règle fondamentale **\[Validé\]**

Dans Nemo, aucune fonctionnalité n’implémente directement un mécanisme de communication avec un modèle d’IA. **Toute opération IA passe par `nemo-ai`.** Cela couvre la sélection du modèle, le cycle d’exécution, les budgets, le découpage Map/Reduce, le runtime, les quotas, les retries, les checkpoints, la persistance et les événements de progression.

Les fonctionnalités métier gardent leurs propres règles : ce qu’elles demandent au modèle, les informations transmises et l’usage du résultat.

### 2.2 Indépendance de la crate **\[Validé\]**

- `nemo-ai` ne dépend ni de `nemo-app`, ni de `nemo-cli`, ni de Digest, ni de Quiz. Aucune dépendance circulaire.
- Elle compile sans `nemo-llm`, `nemo-app` ni `nemo-cli`.
- Elle possède ses propres implémentations : le code générique existant est récupéré, réorganisé et généralisé, pas simplement importé de l’ancienne crate.
- Dépendances indicatives : `nemo-config`, `nemo-vault`, `reqwest`, `rusqlite`, `serde`, `chrono`. La liste définitive reste à valider selon les API de stockage existantes.
- Les modules interagissent par des contrats explicites, pas par des accès directs à des structures privées.

### 2.3 Frontière infrastructure / métier **\[Validé\]**

| Responsabilité | `nemo-ai` | Fonctionnalité métier |
| --- | --- | --- |
| Sélectionner un modèle compatible | Oui | Non |
| Construire la connexion au provider | Oui | Non |
| Respecter les quotas | Oui | Non |
| Mesurer tokens et coûts | Oui | Non |
| Décider One-Shot / Map-Reduce | Oui | Non |
| Exécuter requêtes et retries | Oui | Non |
| Persister réponses et checkpoints IA | Oui | Non |
| Émettre les événements | Oui | Non |
| Définir le prompt métier | Non | Oui |
| Définir le schéma métier | Non | Oui |
| Définir le sens d’une réduction | Non | Oui |
| Valider les règles métier du résultat | Non | Oui |
| Exploiter le résultat dans l’application | Non | Oui |

`nemo-ai` sait exécuter une requête structurée avec un schéma JSON. Il ne doit pas connaître `DigestFragment` ni `QuestionDraft`.

### 2.4 Méthode : construction parallèle en trois phases **\[Validé\]**

On ne transforme pas l’ancienne infrastructure en la remplaçant petit à petit. On construit la nouvelle, puis on migre.

1. **Phase 1, construction.** Nouvelle crate `nemo-ai`, indépendante, avec ses contrats, implémentations, persistance, tests et documentation.
2. **Audit de parité.** Toutes les responsabilités IA existantes y sont représentées et utilisables.
3. **Phase 2, migration.** Débranchement puis rebranchement de Digest, Questions, Topics, Quiz et des autres consommateurs vers `nemo-ai`.
4. **Phase 3, nettoyage.** Suppression de l’ancienne infrastructure uniquement après vérification que tous les consommateurs utilisent `nemo-ai`.

**Interdictions pendant la phase 1 :**

- ne pas supprimer `nemo-llm` ;
- ne pas supprimer `nemo-app/src/ai_operations.rs` ;
- ne pas supprimer les orchestrateurs Digest actuels ;
- ne pas faire basculer les consommateurs prématurément ;
- ne pas créer une façade `nemo-ai` qui délègue à `nemo-llm` ;
- ne pas introduire de dépendance circulaire.

**Critères d’entrée en phase 2** (la compilation seule ne suffit pas) :

1. **Autonomie** : `nemo-ai` compile sans `nemo-llm`, `nemo-app`, `nemo-cli`.
2. **Parité fonctionnelle** : chaque mécanisme IA générique utilisé dans Nemo a son équivalent.
3. **API exploitable** : Digest, Questions, Topics, Quiz et les futures fonctionnalités peuvent exprimer leurs opérations avec les contrats publics.
4. **Validation** : tests unitaires, d’intégration, de persistance, de reprise, de quotas et contrôles d’architecture passent.

S’y ajoute un contrôle : les événements sont sérialisables et assez stables pour être consommés par une future interface Flutter.

### 2.5 Invariants à imposer **\[Validé\]**

| Règle | Garantie recherchée |
| --- | --- |
| Un seul moteur IA | Aucune communication directe avec les providers depuis les consommateurs |
| Une seule résolution | Aucun consommateur ne choisit un provider incompatible |
| Un seul runtime | Aucun appel ne contourne les limites configurées |
| Un seul système de mesure | Chaque tentative sortante est comptabilisée |
| Une seule orchestration générique | One-Shot et Map/Reduce sont décidés par `nemo-ai` |
| Une seule persistance IA | Opérations et checkpoints utilisent les mêmes contrats |
| Une seule convention d’événements | Même progression pour la CLI et Flutter |
| Aucun recalcul silencieux | Un travail validé est réutilisé, ou son recalcul est explicitement autorisé |
| Configuration centralisée | Pas de stratégie ni de plafond arbitraire dispersé dans les consommateurs |

Ces invariants doivent être vérifiés automatiquement autant que possible (tests d’architecture, voir 6.5).

### 2.6 Règles de qualité du dépôt observées dans la conversation

- Clippy strict : `cargo clippy ... --all-targets -- -D warnings`.
- Pas de `expect()` ni `unwrap()`, tests compris : erreurs propagées explicitement.
- Pas de `#[allow]` pour faire taire Clippy.
- Paramètres regroupés dans un contrat typé plutôt que sept arguments positionnels (cas d’`AiExecutionRequest`).
- Contrat de sortie CLI : un renderer unique, aucun `print` natif.
- Contrat d’observabilité : chaque entrée de cas d’usage `NemoApp` et chaque frontière Web porte un span `skip_all` (124 et 5 au dernier contrôle).
- Aucun secret dans les erreurs, résumés ou métadonnées (`fallback`, `operations`).
- Validation complète : `NEMO_SKIP_FORMAT=1 ./scripts/verify.sh`, puis Docker et faster-whisper au vert.
- Chaque livrable laisse le workspace compilable, testé et sans anciens chemins d’exécution concurrents.

### 2.7 Ce qu’on ne veut pas

- Une façade `nemo-ai` au-dessus de `nemo-llm`.
- Un débranchement ou une suppression avant l’audit de parité.
- Déplacer aveuglément prompts, schémas et règles de validation métier dans `nemo-ai`.
- Un `nemo-ai` qui connaît Digest, Quiz, la CLI ou Flutter.
- Un moteur d’exécution propre à chaque fonctionnalité (budget, découpage, Map/Reduce, retries, checkpoints en double).
- Du recalcul silencieux d’un travail déjà validé.
- Des plafonds arbitraires qui décident du comportement normal (1 024, 2 048, 500, 10 000). Seuls restent des garde-fous techniques absolus (mémoire, fichiers, parseurs).
- Inventer les quotas commerciaux d’un fournisseur : une limite non renseignée reste inconnue.
- Changer de modèle sans route alternative compatible, configurée et autorisée.
- Utiliser un provider décisionnel pour corriger un QCM ou un vrai/faux.
- Transformer `nemo-ai` en moteur de manipulation audio.
- Modifier maintenant le système de transcription local.
- Créer une crate séparée uniquement pour les données IA.

## 3. Architecture cible

### 3.1 Positionnement dans le workspace **\[Validé\]**

`nemo-ai` est le socle central de toutes les opérations IA : providers, exécution, runtime, quotas, usage, checkpoints, événements. Il dépend de `nemo-config` pour les defaults applicatifs. Les autres crates le consomment :

- `nemo-app` : cas d’usage et orchestration métier ;
- `nemo-quiz` : questions, sessions, correction métier ;
- `nemo-asr` : transcription et moteurs locaux ;
- `nemo-cli` et la future interface Flutter : présentation et interaction uniquement.

La CLI ne connaît plus `ProviderAdapter`, `FallbackProvider` ni `ProviderRuntimeManager`. Elle demande à l’application d’effectuer une opération IA avec les paramètres nécessaires.

### 3.2 Modules cibles de `nemo-ai` **\[Validé\]**

| Module | Responsabilité |
| --- | --- |
| `providers` | Profils, registre, catalogues de modèles, protocoles, adaptateurs, credentials |
| `capabilities` | Fonctions supportées, compatibilité des modèles, résolution par fonction |
| `routing` | Sélection, defaults, fallback, stratégies de routage |
| `contracts` | Requêtes structurées, réponses, tokens, erreurs, résultats normalisés |
| `budget` | Tokenizers, estimation du contexte, budgets d’entrée et de sortie, segmentation |
| `runtime` | RPM, TPM, quotas journaliers, concurrence, cooldown, retries, réservation des quotas |
| `execution` | One-Shot, Map/Reduce adaptatif, orchestration générique |
| `operations` | Identités, cycle de vie, tentatives, reprise, inspection |
| `checkpoints` | Persistance, validation, empreintes, invalidation, réutilisation |
| `usage` | Registre des consommations, statistiques, compteurs, historiques |
| `events` | Événements normalisés de progression, attente, reprise, terminaison |
| `config` | Chargement, validation, sauvegarde de la configuration propre à l’IA |
| `errors` | Erreurs techniques, de capacité, de quotas, opérations bloquées |

**Écart observé.** Les logs de compilation montrent une organisation plus plate : `adapters.rs`, `adaptive.rs`, `checkpoints.rs`, `engine.rs`, `execution.rs`, `fallback.rs`, `operations.rs`, `outcome.rs`, `retry.rs`, `runtime.rs`, `providers/profile.rs`, `providers/registry.rs`. Ce n’est pas bloquant si les responsabilités restent séparées ; à trancher à l’audit.

### 3.3 Capacités fonctionnelles et protocole **\[Validé\] \[Implémenté\]**

- `ProviderKind` reste le **protocole technique** (quel adaptateur HTTP). La **capacité** dit ce que Nemo demande au modèle. Les deux sont indépendants : un provider Gemini et un provider OpenAI-compatible peuvent tous deux être `text_generation`.
- Capacités introduites : `text_generation`, `decision`, `transcription`, `embeddings`.
- Un profil peut déclarer **plusieurs** capacités, avec un **default indépendant par capacité**. Un ancien profil sans capacité vaut `text_generation`.
- La résolution respecte la capacité demandée, et les chaînes de fallback restent compatibles avec elle.
- On distingue la fonction du provider (ce que Nemo lui demande) de ses capacités techniques (JSON structuré, streaming, contexte disponible, audio accepté, capacité de sortie).
- Un profil de transcription ou de décision ne doit pas devoir déclarer de paramètres propres au Digest.
- Routage cible : Digest, Topics, Questions → `text_generation` ; correction des réponses ouvertes → `decision` ; transcription distante → `transcription`.
- **Statut :** `text_generation`, `decision`, `transcription` et `embeddings` sont déclarées. Les adaptateurs spécialisés de transcription et d’embeddings **ne sont pas construits** **\[Partiel\]**.

### 3.4 Contrat d’exécution et trait métier **\[Validé\] \[Implémenté\]**

Chaque consommateur décrit son opération ; `nemo-ai` fait le reste. Contrat illustratif (pas une API figée) :

```
AiOperationSpec {
  operation_type, capability, operation_key,
  input_fingerprint, prompt_version, schema_version,
  context, execution_strategy
}
```

`AiExecutionRequest` regroupe les paramètres d’une exécution (introduit au correctif Clippy). Le point d’entrée est `AiEngine` ; `AiExecutionEngine` est exporté à la racine.

**Le trait `AiOperationStrategy`** est le contrat public par lequel le métier déclare sa sémantique. Méthodes retenues :

- `operation_type()` et `semantic_version()` (identité de l’opération, entrent dans l’empreinte) ;
- `build_one_shot` : construire la requête unique ;
- `map_items` : découper l’entrée en unités métier ;
- `build_map` : requête Map pour un lot ;
- `build_reduce` : requête de consolidation ;
- `split_oversized_item` : scinder une unité trop grosse ;
- `validate_stage_result` : valider le résultat d’une étape avant checkpoint ;
- `finalize` : assembler le résultat final.

Règles du trait :

- il ne donne **jamais** accès aux providers, aux budgets techniques ni aux mécanismes d’exécution (sinon on recouple le métier à l’infrastructure) ;
- il porte la **sémantique** : Digest dit comment produire et consolider ses fragments ; Questions, comment produire et assembler ses lots en préservant les preuves ; Topics, comment regrouper et dédupliquer ses propositions ;
- `nemo-ai` seul **décide et exécute** la stratégie technique.

### 3.5 Choix One-Shot / Map-Reduce **\[Validé\]**

La fonctionnalité métier ne choisit pas son mode. Le moteur détermine :

- si le contexte tient dans une seule requête ;
- si le budget de sortie suffit ;
- si la génération peut être directe ;
- si le traitement doit être segmenté, et combien de niveaux de réduction sont nécessaires ;
- si le provider sélectionné a les capacités suffisantes.

Il retourne un résultat structuré, l’identifiant d’opération et des métriques.

**Pipeline d’un appel sortant :** réservation des quotas → attente éventuelle → appel → mesure de l’utilisation → persistance de l’événement → résultat.

### 3.6 Checkpoints et reprise **\[Validé\]**

Principes :

- une étape dont les entrées et la configuration effective n’ont pas changé est un acquis réutilisable ;
- une étape qui échoue n’invalide pas les étapes précédentes réussies ;
- quand une source change, seuls les calculs dépendants sont invalidés, les résultats indépendants sont préservés si leur provenance prouve qu’ils restent valides ;
- les checkpoints Map/Reduce existants du Digest ne sont ni supprimés ni contournés : ils sont généralisés.

Contenu minimal d’un checkpoint : identité de l’étape, empreintes des entrées, version du prompt et du schéma, provider et modèle, état et résultat validé, informations d’utilisation, erreurs et tentatives précédentes.

**Signature de checkpoint \[Implémenté\].** Elle tient compte du type et de la version sémantique de l’opération, de la requête, du profil, de son protocole, de la signature de routage et du provider ; elle ignore les changements de quotas et de retries ; elle intègre toute la chaîne de providers.

**Limite assumée.** On ne peut pas garantir qu’un appel distant ne soit jamais facturé deux fois si Nemo s’arrête après la réponse du fournisseur et avant sa persistance durable. On utilise les clés d’idempotence du fournisseur quand elles existent, sinon on réduit cette fenêtre et on garantit la réutilisation dès que la réponse est persistée.

### 3.7 Runtime, quotas et usage **\[Validé\]**

- Enregistrer **chaque tentative** sortante, avec statistiques par provider, modèle, fonction et opération.
- Distinguer tokens estimés et tokens réellement communiqués par le fournisseur.
- Suivre requêtes, erreurs, retries, durées et temps d’attente ; persister après redémarrage.
- Appliquer RPM, TPM, requêtes/jour et tokens/jour **quand ils sont configurés**, et la concurrence maximale.
- Traiter proprement les 429, les `Retry-After` et les cooldowns.
- **Attendre** quand une limite locale est atteinte au lieu d’échouer ; rendre attentes et quotas visibles dans la progression.
- Ne changer de modèle que si une route alternative compatible est configurée et autorisée.
- Prévoir des **groupes de quotas partagés** : deux profils sur le même compte fournisseur ne doivent pas avoir deux compteurs indépendants.
- Commandes de consultation prévues : `nemo ai usage`, `nemo ai usage --provider gemini`, `nemo ai usage --period 7d`.
- **Statut :** gestionnaire RPM/TPM/concurrence/cooldown/retries récupéré et usages persistés **\[Implémenté\]** ; persistance des réservations de quotas et limites journalières **\[Partiel\]**.

### 3.8 Événements de progression **\[Validé\]**

Les événements sont structurés, sérialisables, sans logique d’interface, et indépendants de la CLI comme de Flutter.

| Événement | Informations transmises |
| --- | --- |
| `operation_started` | Identifiant et type d’opération |
| `stage_started` | Étape en cours |
| `progress` | Avancement et unités traitées |
| `quota_wait` | Limite atteinte et attente estimée |
| `request_started` | Provider et modèle utilisés |
| `retry_scheduled` | Motif et prochaine tentative |
| `checkpoint_saved` | Résultat durablement enregistré |
| `stage_completed` | Résultat de l’étape |
| `operation_interrupted` | État permettant la reprise |
| `operation_completed` | Résultat final |
| `operation_failed` | Erreur structurée |

**Statut :** des événements d’exécution standardisés ont été introduits en phase 1 **\[Implémenté\]**. Leur couverture exacte par rapport à cette liste reste à vérifier à l’audit.

### 3.9 Configuration **\[Validé\]**

- `nemo-ai` possède la configuration fonctionnelle des providers : profils, modèles, capacités, credentials, routes, paramètres de runtime. Il expose les API pour la lire, la modifier, la valider et la sauvegarder.
- `nemo-config` garde son rôle de catalogue des defaults applicatifs. Il ne gère pas le fonctionnement des providers.
- Le bloc `llm` de `defaults.json` devient progressivement un bloc `ai` plus générique, avec migration propre des anciennes configurations.
- Defaults actuels de `nemo-config` concernés : `LlmDefaults`, `ProviderRuntimeDefaults`, `ProviderTokenizerDefaults`, `ProviderRequestAccountingDefaults`, `ProviderModelContractDefaults`, `ProviderDigestBudgetDefaults`, `RetryDefaults`.
- Chargement de `providers.toml`, sauvegarde des profils, résolution des defaults, construction des adaptateurs, des routes de fallback et du gestionnaire de runtime : tout passe de la CLI à `nemo-ai`.
- Commandes conservées, mais déléguant à `nemo-ai` : `nemo config providers list`, `add`, `edit`, `default`.
- **Statut :** bloc `ai` ajouté à `nemo-config` sans supprimer `llm` ; un ancien `defaults.json` installé sans bloc `ai` reste compatible ; les plafonds arbitraires de retry (par exemple 10 tentatives) ont été retirés du schéma `ai` **\[Implémenté\]**.

### 3.10 Persistance **\[Validé\]**

Deux catégories de données, une seule responsabilité logicielle (`nemo-ai`), sans nouvelle crate dédiée.

| Catégorie | Emplacement | Contenu |
| --- | --- | --- |
| Données globales | Répertoire de données utilisateur (`user_data_directory()` de `nemo-config`) | Catalogue des utilisations, compteurs, réservations de quotas, historiques, statistiques, cooldowns persistants |
| Données liées à un Vault | Stockage du Vault | Opérations IA, prompts historiques, requêtes, réponses, résultats intermédiaires, checkpoints, provenance |

Pourquoi les séparer : deux Vaults qui utilisent le même compte Gemini doivent voir leurs consommations cumulées ; plusieurs processus Nemo ne doivent pas réserver en même temps une capacité disponible une seule fois. Les checkpoints restent liés aux ressources et à l’identité du Vault.

Choix technique privilégié : SQLite avec transactions pour les réservations et historiques de consommation, artefacts persistés pour les résultats volumineux.

**Statut :** magasin générique d’opérations, de checkpoints et d’événements d’usage dans `nemo-ai` **\[Implémenté\]** : réponse brute bornée et écrite atomiquement, récupération d’une réponse écrite avant la mise à jour du manifeste, rejet des chemins hors Vault et des liens symboliques, migration des anciens enregistrements. Réservations de quotas persistées et reprise après crash entre la réponse brute et le checkpoint : **\[Partiel\]**.

### 3.11 Préparation de Flutter **\[Validé\]**

L’archive ne contient pas de client Flutter. Le transport (bridge Rust/Dart, IPC ou autre) n’est donc pas supposé. On prépare les contrats :

- `nemo-ai` expose des opérations identifiables et des événements sérialisables ;
- `nemo-app` expose des cas d’usage indépendants de la CLI ;
- un client doit pouvoir soumettre une opération, recevoir son identifiant, écouter sa progression, afficher étapes et attentes, reprendre, annuler ou confirmer un recalcul, puis afficher le résultat.

Le moteur IA ne connaît ni Flutter, ni les composants graphiques, ni les commandes terminal.

## 4. Cartographie de l’existant à récupérer **\[Validé\]**

Le but n’est pas de déplacer les fichiers tels quels, mais de séparer, dans chacun, les responsabilités génériques (vers `nemo-ai`) des responsabilités propres au métier (vers le consommateur). C’est cette distinction qui évite de recréer un spaghetti à l’intérieur de `nemo-ai`.

### 4.1 Depuis `nemo-llm`

| Existant | Destination dans `nemo-ai` |
| --- | --- |
| Adaptateurs HTTP Anthropic, Gemini, OpenAI, Ollama (et llama.cpp, OpenAI-compatible) | `providers` |
| Credentials et Keyring | `providers` (credentials) |
| Profils et registre de providers | `providers` |
| Fallback entre modèles | `routing` |
| Contrats de requêtes et réponses | `contracts` |
| Retry et gestion des erreurs | `runtime` |
| RPM, TPM, concurrence, cooldown | `runtime` |
| Tokenizers et estimation des tokens | `budget` |
| Accounting des requêtes | `budget` |
| Capacités et budgets des modèles | `capabilities` |
| Issues métier bloquantes typées (`outcome`) | Présent dans `nemo-ai` (`outcome.rs`) : à vérifier à l’audit |

**À ne pas déplacer aveuglément** (schémas, types de résultat et prompts propres au métier, ils restent chez leurs consommateurs) : `digest.rs`, `digest_enrichment.rs`, `digest_fragment.rs`, `question_generation.rs`, `source_questions.rs`, `topic_suggestions.rs`.

### 4.2 Depuis `nemo-app`

| Fichier | Responsabilité actuelle | Évolution |
| --- | --- | --- |
| `ai_operations.rs` | Opérations, tentatives, réponses, états, artefacts | Vers `nemo-ai` (opérations) |
| `digest/orchestration.rs` | Orchestration Map/Reduce et runtime | Séparer l’orchestrateur générique du traitement Digest |
| `digest/persistence.rs` | Checkpoints Map | Moteur générique dans `nemo-ai` |
| `digest/reduce_persistence.rs` | Checkpoints Reduce | Moteur générique dans `nemo-ai` |
| `digest/planner.rs` | Découpage des entrées en unités | Séparer planification générique et règles Digest |
| `service/ai.rs` | Inspection, reprise, gestion des opérations IA | Mécanismes vers `nemo-ai`, cas d’usage dans l’application |
| `service/digest_context.rs` | Préparation du paquet (`packet_id`) | Idempotence par empreinte sémantique |
| `service/digest_generation.rs` | Pipeline génération, questions sources, enrichissement, finalisation | Étapes reprenables |
| `service/digest_source_questions.rs` | Extraction des questions déjà présentes | Logique métier + batcher via le moteur |
| `service/digest_enrichment.rs` | Enrichissement | Logique métier + moteur ; déclenchement structuré |
| `service/questions.rs` | Génération de questions | Lots avec checkpoints |
| `service/topics.rs` | Topics | Génération progressive via le runtime |

### 4.3 Ce qui ne bouge pas

`nemo-asr` (moteurs locaux, fichiers audio, segments, validations, récupération des transcriptions), la correction déterministe des QCM et vrai/faux dans `nemo-quiz`, et tout le système de transcription local.

## 5. Plan de réalisation

### 5.1 Programme validé

Ce programme remplace l’ordre initial en sept chantiers, avec un moteur commun d’abord.

| Étape | Contenu | Résultat attendu |
| --- | --- | --- |
| 1. Fondations et extraction (priorité 1) | Créer la crate ; récupérer et réorganiser les fondations de `nemo-llm` ; persistance générique des opérations IA ; capacités fonctionnelles ; centraliser profils, routage, defaults, configuration ; retirer de la CLI la construction des providers ; API publique stable | Un seul point d’entrée pour les providers IA |
| 2. Moteur d’exécution universel (priorité 2) | Contrat commun d’opération ; exécution des requêtes structurées ; choix automatique One-Shot / Map-Reduce ; segmentation contextuelle ; planification générique ; réduction progressive ; contrats de validation et de restitution | Aucune fonctionnalité n’a son propre moteur IA |
| 3. Runtime, usage, checkpoints (priorité 3) | Catalogue persistant des appels ; quotas RPM, TPM, journaliers, concurrence ; réservation et libération ; retries, cooldown, fallback ; identité et empreintes ; checkpoints génériques et invalidation sélective ; reprise ; événements normalisés | Une opération IA est suivie et récupérable quel que soit son consommateur |
| 4. Migration de Digest, Topics, Questions | Supprimer leurs gestionnaires IA locaux ; déclarer leurs opérations via les contrats communs ; récupérer prompts et schémas métier ; batching intelligent ; réutiliser les résultats ; décomposer la pipeline Digest | Les fonctionnalités utilisent réellement le nouveau moteur |
| 5. Migration application et interfaces | Cas d’usage IA centralisés dans les services applicatifs ; retours et événements uniformisés ; commandes `nemo ai` ; fin des appels directs aux providers dans la CLI ; contrats prêts pour Flutter | CLI, interface graphique et futurs clients partagent les mêmes cas d’usage |
| 6. Capacités supplémentaires | Provider décisionnel et correction des questions ouvertes ; contrat de transcription distante ; extensions futures (embeddings, analyse multimodale) | Les nouveautés s’ajoutent par extension des contrats |

Lecture (interprétation) : les étapes 1 à 3 forment la **phase 1** ; les étapes 4 et 5 la **phase 2** ; l’étape 6 vient ensuite ; le **nettoyage** est la phase 3. Correspondance avec les sept chantiers initiaux : types de providers → étape 1 ; usage et quotas → étape 3 ; préparation et lancement Digest → étape 4 ; checkpoints de la pipeline → étapes 3 et 4 ; batching → étape 4 ; provider décisionnel → étape 6 ; transcription distante → étape 6, chantier ultérieur et indépendant.

### 5.2 Phase 1 : où on en est

| Patch | Contenu | Résultat chez toi |
| --- | --- | --- |
| `nemo-ai-phase1-foundation` | Crate `nemo-ai`, bloc `ai` dans `nemo-config` (33 fichiers, 10 234 lignes ajoutées) | 3 erreurs de compilation |
| `phase1-compile-fix` | Export de `AiExecutionEngine`, emprunt dans `fingerprint()`, retrait de `Eq` sur `ResolvedProvider`, import inutilisé | Compile ; 61 tests sur 62 |
| `phase1-post-test-fix` | Plafond de retry retiré (11 tentatives acceptées), `.into()` inutiles, code mort `merge_json`, `expect`/`unwrap` des tests, 2 corrections Clippy dans `nemo-app` | 62 tests sur 62 |
| `phase1-clippy-api-fix` | `AiExecutionRequest`, retrait d’un `#[must_use]` redondant sur `AiEngine::new()` | Clippy `nemo-ai` propre |
| `nemo-llm-test-clippy-fix`, puis `signature-fix` | `expect`/`unwrap` des tests de `nemo-llm` (9 erreurs), puis signatures de tests incohérentes | Tout vert, `verify.sh` compris |

**Leçon de processus.** Les patchs ont été produits sans toolchain Rust. Chaque livrable doit donc être validé sur ta machine : `cargo check`, `cargo test`, `cargo clippy -D warnings`, puis `verify.sh`.

**Contenu livré** **\[Implémenté\]** : providers et adaptateurs, capacités, profils, routage et fallback, budgets et tokenizers (tiktoken, SentencePiece, `tokenizer.json` HuggingFace vérifié par hash et mis en cache), runtime, opérations, checkpoints, catalogue d’usage, événements, trait `AiOperationStrategy`, configuration `ai`.

**Écarts connus à la fin de la phase 1** **\[Partiel\]** :

1. adaptateurs spécialisés de transcription et d’embeddings non construits ;
2. persistance des réservations de quotas et limites journalières à compléter ;
3. reprise après crash entre la réponse brute reçue et la création du checkpoint à renforcer.

**Aucun consommateur n’est rebranché.** `nemo-llm`, `ai_operations.rs`, les orchestrateurs Digest et la construction des providers par la CLI restent en place. Les seules retouches du code historique sont des corrections de lint dans les tests de `nemo-llm` et deux dans `nemo-app`.

**La phase 1 n’est pas auditée et ne doit pas être considérée comme terminée** avant le verdict de la partie 6.

### 5.3 Phase 2 : débranchement et rebranchement

**Précondition :** audit de la partie 6 avec un verdict « go ».

**Règle :** une fois un consommateur migré, il n’a plus qu’un seul chemin d’exécution IA, celui de `nemo-ai`. La suppression globale de l’ancien code se fait en phase 3. Chaque migration doit reproduire le comportement existant et laisser `verify.sh` au vert.

**5.3.1 Résolution et CLI.** La CLI ne construit plus de providers. Les commandes de configuration délèguent à `nemo-ai`. Digest, Questions et Topics demandent explicitement `text_generation`, et plus aucun consommateur ne partage implicitement `digest.provider`.

**5.3.2 `digest prepare` idempotent.** On construit une empreinte sémantique du paquet : ressources sélectionnées et exclues, empreintes du contenu source, paramètres d’extraction, versions de transcription approuvées, extraits réellement préparés, lexique et éléments qui influencent le paquet. Une relance sans changement réutilise le paquet existant et affiche clairement que les sources n’ont pas changé.

**5.3.3 `digest run` sans recalcul silencieux.**

| Situation | Comportement |
| --- | --- |
| Un run terminé existe avec les mêmes entrées | Demander confirmation avant de recalculer |
| Un run incomplet existe avec les mêmes entrées | Proposer de le reprendre |
| Un run incomplet existe mais les sources ont changé | Proposer de terminer l’ancien run ou de l’abandonner explicitement avant le nouveau |

Le mode non interactif exige lui aussi une confirmation explicite pour recalculer un résultat valide. Un changement de documentation ne fait jamais disparaître silencieusement un travail en cours. `digest resume` fonctionne aussi pour les runs One-Shot.

**5.3.4 Pipeline Digest en étapes reprenables.**

1. Préparation du contexte : paquet et empreinte, réutilisés si rien n’a changé.
2. Génération principale : One-Shot ou Map/Reduce, tous deux reprenables ; checkpoints Map/Reduce existants préservés.
3. Extraction des questions sources : lots indépendants, réponses validées, checkpoints persistés.
4. Enrichissement pédagogique : lots indépendants, résultats validés, checkpoints persistés.
5. Finalisation : assemblage, validation, persistance du Digest, publication.

Une étape qui échoue n’invalide pas les précédentes.

**5.3.5 Extraction des questions sources.** Un batcher fondé sur le budget réel du prompt : agréger plusieurs extraits, suivre la consommation estimée du contexte, ajouter des extraits tant que la requête reste sûre, envoyer une requête multi-sources, extraire autant de questions que nécessaire, conserver les références de chaque page ou segment, valider la réponse avant le checkpoint du lot. La validation actuelle doit accepter plusieurs sources de preuves dans une même requête. Les constantes 500, 10 000 et 1 024 sont centralisées dans la configuration ou dérivées des capacités du modèle ; seuls restent des garde-fous techniques absolus.

**5.3.6 Génération de questions.** Requête groupée quand elle tient dans le contexte ; sinon plusieurs lots de concepts approuvés, chaque lot persisté avant de continuer.

**5.3.7 Topics.** Fin de la requête monolithique et de l’appel direct au provider : génération progressive, consolidation des propositions, déduplication, checkpoints, passage obligatoire par le runtime.

**5.3.8 Enrichissement.** Éléments découpés selon les budgets réels, résultats validés fusionnés sans perdre leur provenance ; le plafond de 2 048 tokens ne décide plus du comportement. On distingue deux choses : les instructions générales de l’utilisateur, qui enrichissent le contexte des étapes concernées (déjà transmises au Map), et l’activation d’une étape qui consomme du compute. La détection par formulations françaises (`requests_explicit_enrichment`) doit disparaître. Reste **\[À confirmer\]** : activation par option ou paramètre structuré uniquement (recommandé), ou consigne claire suffisante.

**5.3.9 Quiz : correction des questions ouvertes.** Une opération de correction qui demande la capacité `decision` : transmettre la question, la réponse officielle et la réponse de l’utilisateur, demander une évaluation structurée, enregistrer le résultat et son explication. Le correcteur reconnaît une réponse sémantiquement équivalente. QCM et vrai/faux restent corrigés localement, sans IA.

**5.3.10 Application et interfaces.** Cas d’usage IA centralisés, retours et événements uniformisés, commandes `nemo ai`, CLI sans appels directs aux providers, contrats consommables par Flutter.

**5.3.11 Transcription distante (ultérieur).** Contrat `TranscriptionProvider` distinct de `LlmProvider`, couvrant la transcription de fichiers, les traitements asynchrones de gros fichiers et le temps réel en streaming. Le local reste disponible et privilégié par défaut ; la stratégie distante se choisit ensuite au niveau approprié de la configuration.

**Ordre interne proposé \[À confirmer\] :** 5.3.1, puis 5.3.2 à 5.3.4, puis 5.3.5 et 5.3.8, puis 5.3.6 et 5.3.7, puis 5.3.10, puis 5.3.9 et 5.3.11.

### 5.4 Phase 3 : nettoyage

**Préconditions :** tous les consommateurs utilisent `nemo-ai` (vérifié par recherche dans le code et tests d’architecture), parité confirmée, `verify.sh` au vert.

**À supprimer ou relocaliser :**

- `nemo-llm`, après relocalisation de ses modules métier (`digest.rs`, `digest_enrichment.rs`, `digest_fragment.rs`, `question_generation.rs`, `source_questions.rs`, `topic_suggestions.rs`) chez leurs consommateurs ;
- `nemo-app/src/ai_operations.rs` ;
- les parties génériques de `digest/orchestration.rs`, `persistence.rs`, `reduce_persistence.rs`, `planner.rs` ;
- les mécanismes IA de `service/ai.rs` ;
- la construction des providers dans la CLI ;
- le bloc `llm` de `nemo-config` une fois les configurations migrées ;
- les plafonds arbitraires remplacés par la configuration ou les capacités.

**Contrôles de fin :** plus aucune référence à `nemo_llm` ; aucun `ProviderAdapter` hors de `nemo-ai` ; documentation à jour ; tests d’architecture conservés en permanence dans `verify.sh`.
