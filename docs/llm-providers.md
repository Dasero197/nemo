# Fournisseurs IA — architecture multi-provider

Nemo conserve un seul port applicatif (`LlmProvider`) et des adaptateurs d'infrastructure indépendants. Aucun type d'API fournisseur n'entre dans `nemo-domain`, les schémas d'artefacts ou les contrats de digest.

## Protocoles intégrés

| Type de profil | Protocole | Utilisation |
|---|---|---|
| `anthropic` | Anthropic Messages (`/v1/messages`) | Claude et services implémentant réellement l'API Messages |
| `gemini` | Gemini `generateContent` | API Google Gemini |
| `openai` | OpenAI Chat Completions avec JSON Schema | API officielle OpenAI |
| `openai-compatible` | Chat Completions avec JSON mode | Services tiers compatibles, notamment gateways et serveurs auto-hébergés |
| `ollama` | Ollama `/api/chat` avec champ `format` JSON Schema | Runtime local Ollama |
| `llama-cpp` | Chat Completions avec JSON Schema | `llama-server` local |

Les fournisseurs compatibles OpenAI utilisent volontairement le mode JSON portable ; Nemo contrôle toujours localement le schéma et les références de preuve. Les adaptateurs qui prennent nativement en charge JSON Schema transmettent également une version normalisée du schéma au serveur. Les traductions tiennent compte des différences de dialecte (par exemple les champs obligatoires/nullable du mode strict et le format `responseFormat.text` de Gemini). Les contraintes métier non portables restent vérifiées localement par `DigestDraft` après réception. Pour la génération Digest One-Shot, le modèle cite les `chunk_id` fournis dans le paquet ; Nemo résout ces références vers la ressource et ses coordonnées de page ou de temps canoniques. Le modèle ne génère donc pas lui-même les timestamps d'une preuve audio. Un service tiers n'est pas rendu compatible par son seul nom ou parce qu'il accepte du texte : il doit respecter le protocole sélectionné. Un fournisseur avec une API propriétaire différente nécessitera un adaptateur supplémentaire implémentant `LlmProvider`, sans modification du domaine.

## Configuration CLI

Les profils sont sauvegardés dans le répertoire de configuration utilisateur (`providers.toml`), pas dans `nemo-vault.toml`. `nemo setup` peut configurer le vault et le profil, puis proposer une saisie masquée de la clé pour l'enregistrer dans le trousseau ; hors mode interactif, ou pour la mise à jour ultérieure, utilise la commande dédiée :

```bash
nemo config providers add <id> --kind <type> --model <model-id>   [--base-url <url>] [--allow-insecure-http] [--api-key-env <ENV_NAME>] [--default]
nemo config providers list
nemo config providers use <id>
nemo config providers remove <id>
```

Exemples :

```bash
nemo config providers add claude --kind anthropic --model claude-model   --api-key-env ANTHROPIC_API_KEY
nemo config providers add gemini --kind gemini --model gemini-model   --api-key-env GEMINI_API_KEY
nemo config providers add openai --kind openai --model gpt-model   --api-key-env OPENAI_API_KEY --default
nemo config providers add openrouter --kind openai-compatible --model model-id   --base-url https://openrouter.example/api/v1 --api-key-env OPENROUTER_API_KEY
nemo config providers add omniroute-best --kind openai-compatible --model best-model   --base-url http://omniroute.me/v1 --allow-insecure-http
nemo config providers add local --kind ollama --model gemma4:e2b
nemo config providers add llama --kind llama-cpp --model local-model   --base-url http://127.0.0.1:8080/v1
```

Par défaut, les endpoints distants doivent utiliser HTTPS ; HTTP reste accepté sans option pour les hôtes loopback (`localhost`, `127.0.0.1`, `::1`). Pour un endpoint HTTP supplémentaire explicitement considéré comme fiable (par exemple un reverse proxy sur un réseau local maîtrisé), ajoute `--allow-insecure-http` à `providers add` (alias `--force-http`). Cette dérogation est enregistrée dans le profil `providers.toml` sous `allow_insecure_http` et n'affecte aucun autre fournisseur. Elle ne doit être utilisée que sur un réseau de confiance : **HTTP ne chiffre ni les prompts et réponses, ni les en-têtes d'authentification contenant la clé API**. Un reverse proxy ne chiffre pas le tronçon client→proxy lorsqu'il est appelé en HTTP. Préfère HTTPS avec un certificat reconnu dès que possible. Pour revenir au comportement strict, recrée/met à jour le profil sans `--allow-insecure-http` (son endpoint doit alors être HTTPS ou loopback).

Pour un profil distant dont l'utilisation est autorisée par les conditions du fournisseur, le parcours générique est :

```bash
nemo config providers add <profile-id> --kind <provider-kind> --model <model-id>
nemo config providers set-credential <profile-id>
nemo config providers credential-status <profile-id>
```

Les clés API ne sont pas des arguments de commande et aucun champ de profil n'accepte une valeur secrète. `--api-key-env` ne stocke que le **nom** d'une variable d'environnement, jamais la valeur du secret. Le résolveur consulte d'abord le trousseau système (Secret Service sous Linux), puis cette variable en repli. `set-credential` saisit le secret de façon masquée, demande une confirmation, l'enregistre puis vérifie sa relecture ; `credential-status` diagnostique la source disponible sans révéler la valeur. Sous Linux, le backend D-Bus Secret Service de `keyring` entraîne aussi une dépendance native au runtime `libdbus-1.so.3` (paquets `libdbus-1-3` sous Ubuntu, `dbus-libs` sous Fedora, `dbus` sous Arch). Cette bibliothèque est nécessaire au chargement du binaire, même si aucun trousseau n'est utilisé. L'accès effectif aux secrets requiert en plus une session D-Bus et un fournisseur Secret Service disponible et déverrouillé, par exemple GNOME Keyring. Sur Fedora, la compilation de ce backend nécessite les fichiers de développement D-Bus (`dbus-devel`). `remove-credential` supprime le secret. La clé n'est chargée en mémoire que pour les appels. Vérifie toujours les conditions d'âge, les règles de confidentialité et les limites du fournisseur avant d'utiliser un adaptateur distant.

Les endpoints distants doivent utiliser HTTPS, sauf dérogation explicite `allow_insecure_http` limitée au profil concerné ; HTTP reste aussi accepté pour les hôtes loopback (`localhost`, `127.0.0.1`, `::1`) utilisés par les runtimes locaux. Les redirections HTTP sont désactivées pour empêcher le transfert accidentel d'une clé vers un autre hôte. Les corps de réponse sont bornés ; les corps d'erreur ne sont pas recopiés dans les erreurs Nemo afin de ne pas exposer d'éventuels secrets renvoyés par un gateway.

Les erreurs HTTP sont classées sans exposer le corps fournisseur : `503/502/504` signifie une indisponibilité temporaire, `429` un quota ou une limite de débit, `401/403` un problème d'identification ou d'autorisation, et `404` un modèle ou endpoint inexistant. Les erreurs temporaires reconnues sont maintenant réessayées automatiquement selon la politique du profil ; les erreurs d'authentification, de configuration, de schéma et de réponse invalide ne sont jamais répétées automatiquement.

La politique est stockée dans chaque entrée de profil `providers.toml` sous `retry_policy`. Les profils existants qui ne possèdent pas cette section reçoivent les valeurs prudentes par défaut : trois tentatives au total, délai exponentiel de 500 ms plafonné à 8 s, jitter de 20 % et prise en charge de `Retry-After` jusqu'à 60 s. Elle peut être ajustée manuellement, par exemple :

```toml
schema_version = 1
default_provider = "openai-main"

[[providers]]
id = "gemini-main"
kind = "gemini"
model = "gemini-flash-latest"

[providers.retry_policy]
max_attempts = 3
base_delay_ms = 500
max_delay_ms = 8000
max_retry_after_seconds = 60
jitter_percent = 20
```

Les délais `Retry-After` numériques et HTTP-date sont reconnus. Si le serveur demande un délai supérieur au maximum configuré, Nemo ne réessaie pas trop tôt : l'erreur est remontée au routeur ; une chaîne fallback explicitement configurée peut alors essayer le profil suivant. Le manifeste du run conserve la politique et les compteurs d'appels/retry, sans secrets.

## Contrat de transport

- Timeouts de connexion et de requête bornés à la valeur du profil.
- Retry borné : timeouts, erreurs de transport, HTTP 408/425/429/500/502/503/504 ; nombre total de tentatives et délais configurables dans le profil.
- Aucun retry des erreurs 400/401/403/404, des requêtes invalides, des réponses JSON invalides ou des preuves métier invalides.
- Backoff exponentiel plafonné avec jitter ; `Retry-After` est respecté lorsqu'il est présent et reste dans la limite configurée.
- Les réponses brutes JSON, l'alias de modèle demandé et les compteurs de tokens disponibles sont rendus au niveau du contrat commun pour audit.
- Le contenu généré reste un brouillon. `ProviderAdapter` ne l'approuve pas et ne remplace pas la validation de `DigestDraft` ni la revue humaine.
- Chaque génération structurée utilise maintenant une enveloppe Nemo Outcome v1 : `outcome: "success"` contient le payload métier dans `result` et `issue: null`; `outcome: "blocked"` impose `result: null` et un diagnostic typé dans `issue`.
- Le modèle doit faire de son mieux par défaut. Les incertitudes ou contradictions localisées restent dans un résultat prudent; `blocked` est réservé aux entrées essentielles si incohérentes, inutilisables ou incomplètes qu'un résultat serait trompeur ou contre-productif.
- Une issue bloquante cite uniquement des identifiants fournis à l'opération et propose de 1 à 5 actions concrètes. Nemo l'expose sous le code `model_outcome_blocked`; elle n'entraîne ni retry, ni fallback, ni escalade du budget de sortie.
- Les succès historiques au format métier direct restent lisibles. Un blocage Map/Reduce arrête le résultat final sans invalider les checkpoints déjà validés; l'utilisateur peut corriger la session puis reprendre.
- La capacité `json_schema` est annoncée selon le protocole utilisé. Pour `openai-compatible`, seul le JSON mode est présumé portable et le schéma complet est contrôlé localement.
- Le streaming n'est pas implémenté par cet adaptateur synchrone ; les capacités l'indiquent explicitement.
- Pour Gemini GenerateContent, la sortie JSON utilise `generationConfig.responseFormat.text` avec `mimeType: APPLICATION_JSON` et le schéma JSON normalisé. La clé est envoyée dans `x-goog-api-key`, jamais dans l'URL.

## Contrat de modèle, comptage et marges d'utilisation

Chaque `ProviderProfile` décrit le contrat technique utilisé par le moteur de budget adaptatif. Il sépare les capacités déclarées du modèle, les caractéristiques du tokenizer, les surcoûts de format de requête et les plafonds d'utilisation. Ces champs sont propres au profil : deux profils qui ciblent le même fournisseur peuvent déclarer des contextes, tokenizers, endpoints ou politiques différents.

Capacités déclarées :

- `max_context_tokens` : fenêtre de contexte annoncée pour le modèle.
- `max_input_tokens` : plafond d'entrée indépendant lorsqu'il diffère de la fenêtre globale ; s'il est absent, la limite de contexte sert de plafond d'entrée.
- `max_supported_output_tokens` : capacité maximale de sortie, distincte du budget demandé pour une requête.
- `model_contract.context_accounting` : `shared_window` lorsque l'entrée et la sortie partagent la fenêtre, ou `separate_input_output` lorsqu'elles sont déclarées séparément.

Les pourcentages `context_utilization_percent` et `output_utilization_percent` définissent la marge opérationnelle du profil. Le calcul des budgets applique ces marges avant les ratios One-Shot/Map/Reduce existants. Les budgets restent calculés et ne sont pas enregistrés comme des capacités du modèle. La valeur `max_estimation_error_percent` définit la tolérance acceptée pour les comptages approximatifs.

Le sous-objet `model_contract.tokenizer` décrit le backend : `provider_estimate`, `tiktoken`, `hugging_face`, `sentence_piece` ou `provider_reported`. Nemo charge localement les encodages tiktoken disponibles et les fichiers Hugging Face/SentencePiece configurés. Les fichiers locaux doivent déclarer une empreinte SHA-256 ; elle est vérifiée avant le comptage et le tokenizer est mis en cache en mémoire. Les chemins relatifs de `providers.toml` sont résolus depuis le répertoire de configuration utilisateur. `provider_reported` n'est pas utilisable comme compteur pré-appel ; un repli vers l'estimateur du profil doit être explicitement autorisé. Aucun backend Gemini local exact n'est déclaré sans validation différentielle : utiliser une configuration tokenizer locale compatible vérifiée ou un estimateur avec son incertitude explicite.

Le sous-objet `model_contract.request_accounting` déclare les coûts fixes, par message et par outil, ainsi que la politique de comptage multimodale (`unsupported`, `provider_reported`, `configured_estimate`). Le comptage canonique inclut les instructions système, le prompt rendu, le schéma et l'overhead déclaré ; les sous-comptages source/métadonnées servent au diagnostic et ne sont pas additionnés deux fois.

Les defaults génériques sont centralisés dans `config/defaults.json`, sous `llm.model_contract`, `llm.tokenizer` et `llm.request_accounting`. Les profils historiques sans ces champs restent lisibles grâce à la désérialisation additive ; leurs valeurs effectives proviennent de l'instance chargée par `nemo-config`, puis sont persistées lors de leur prochaine modification. Le registre conserve actuellement `schema_version = 1` car cette extension n'altère pas la structure des données existantes.

Commandes de configuration :

```bash
# Capacités et marges du modèle
nemo config providers set-model-limits <profile-id> \
  --max-context-tokens <tokens> \
  --max-input-tokens <tokens> \
  --max-output-capacity-tokens <tokens> \
  --context-accounting shared-window \
  --context-utilization-percent <1-100> \
  --output-utilization-percent <1-100> \
  --max-estimation-error-percent <0-100> \
  --context-safety-reserve-tokens <tokens> \
  --output-safety-reserve-tokens <tokens>

# Backend et identité du tokenizer local
nemo config providers set-tokenizer <profile-id> \
  --backend provider-estimate|tiktoken|hugging-face|sentencepiece|provider-reported \
  --counting-scope text-only|chat-messages|chat-messages-and-tools|provider-specific

nemo config providers inspect <profile-id>
nemo digest plan <reference> --explain
nemo digest estimate <reference>
nemo digest runs show <run-ref> --budget
nemo digest usage <run-ref>

# Surcoûts de requête et multimodalité
nemo config providers set-request-accounting <profile-id> \
  --fixed-overhead-tokens <tokens> \
  --per-message-overhead-tokens <tokens> \
  --per-tool-overhead-tokens <tokens> \
  --multimodal-accounting unsupported|provider-reported|configured-estimate

nemo config providers list
```

En mode humain, `providers list` présente les capacités, les budgets sûrs et les budgets Digest calculés (entrée/sortie), puis les informations de tokenizer, quotas runtime et fallbacks en tableaux. Les valeurs RPM/TPM indiquent uniquement les limites locales configurées dans Nemo ; « non configuré » ne signifie pas que le fournisseur n'impose aucun quota. `providers inspect <id>` affiche le même résumé pour le profil demandé, suivi de sa configuration détaillée. Les deux commandes conservent leur structure destinée aux scripts avec `--json`.

Les paramètres absents d'une commande restent inchangés. `set-model-limits` invalide uniquement les budgets dérivés qui sont recalculés depuis le contrat du profil ; il ne remplace pas les ratios non concernés. Les profils fallback doivent déclarer leurs propres capacités et sont comparés à la route principale après application de leurs marges d'utilisation.

## Pipeline Digest Map-Reduce et reprise

Les gros paquets peuvent être traités en Map-Reduce tandis que les petits paquets conservent le chemin `single_shot`. Le plan Map utilise des plages UTF-8 et un budget de tokens estimé ; chaque unité produit un `DigestFragment` validé et checkpointé. Reduce consolide les fragments par niveaux, puis résout les preuves depuis le paquet original avant de produire un digest `needs_review`.

Les artefacts de chaque unité et de chaque tentative sont conservés sous `.nemo/digests/runs/<session-id>/run-<run-id>/pipeline/`. Les index Map/Reduce enregistrent le fournisseur, le profil et le modèle effectivement utilisés. La commande `nemo digest runs list` affiche les runs candidats à la reprise ; `nemo digest resume <run-ref>` crée une nouvelle tentative du même job et réutilise les checkpoints valides sans modifier la tentative source. La reprise vérifie la configuration du profil et la chaîne de routage, l'identité SHA-256 du paquet ainsi que les versions du digest et de l'orchestrateur.

Les boucles Map et Reduce sont actuellement séquentielles. Les limites RPM/TPM et cooldown sont partagées dans le processus, mais ne sont pas persistées entre deux exécutions Nemo. Les plans Map et Reduce nouveaux sont vérifiés en comptant la requête structurée complète avec le tokenizer actif ; les budgets d'entrée et de sortie sûrs et l'estimation de sortie du profil déterminent la segmentation et le regroupement. Les réserves fixes d'entrée/contexte et de sortie sont configurables dans chaque profil. Les plans historiques restent immuables et sont revalidés avant reprise. Chaque tentative Map/Reduce conserve ses usages rapportés, estimation d'entrée, durée, budget demandé, finish reason et version du tokenizer, sans recopier le prompt dans les statistiques. `nemo digest usage` expose les percentiles du run et l'historique persistant de calibration par provider, modèle, étape et type de contenu ; les P95 disponibles ajustent les estimations de sortie ultérieures. Les backends `provider_estimate` et `provider_reported` avec repli restent approximatifs ; l'incertitude déclarée apparaît dans le diagnostic. `run` et `resume` affichent les étapes réelles avec un spinner terminal et un historique récent ; en mode `--json`, ces événements restent sur `stderr`. Voir le [guide des budgets adaptatifs](./digest-adaptive-budget.md).

## Secrets et validation des profils

Les clés peuvent être conservées dans le trousseau du système ou référencées
par une variable d'environnement. `setup` ne contacte pas les fournisseurs et
ne vérifie pas la disponibilité d'un service distant ; celle-ci est constatée
au premier appel explicite. Les profils et leurs limites doivent être
renseignés à partir des informations du modèle réellement configuré.

## Capacités de modèle et budgets Digest calculés par profil

Chaque profil doit déclarer les capacités du modèle réellement associé à son endpoint : `max_context_tokens` et `max_supported_output_tokens`. Nemo ne déduit plus ces capacités à partir du type de fournisseur, du nom commercial ou d'une table de modèles codée dans l'application. Un profil sans ces capacités reste affichable et éditable, mais ne peut pas lancer de génération Digest tant que les limites ne sont pas renseignées.

Les ratios de calcul sont enregistrés dans chaque profil sous `digest_budget_ratios`. Lorsqu'un profil historique ne possède pas encore ce bloc, Nemo charge les ratios génériques depuis `config/defaults.json` (`llm.digest_budget`) ; dès qu'une commande modifie et sauvegarde le profil, les ratios effectifs sont écrits dans `providers.toml`. Ils peuvent ensuite être réglés indépendamment pour chaque modèle. Ces valeurs sont des proportions, jamais des budgets absolus : le même algorithme sert aux profils Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp.

Exemple de profil persisté (les capacités sont renseignées avec les valeurs publiées pour le modèle réellement ciblé ; les ratios peuvent être omis à la création pour recevoir les défauts génériques, puis personnalisés) :

```toml
[[providers]]
id = "gemini-main"
kind = "gemini"
model = "model-id"
# max_context_tokens et max_supported_output_tokens sont définis
# séparément à partir de la fiche du modèle via set-model-limits.

[providers.digest_budget_ratios]
context_overhead_divisor = 256
single_shot_input_context_divisor = 32
single_shot_output_capacity_divisor = 2
single_shot_output_compression_divisor = 4
map_input_context_divisor = 32
map_overlap_divisor = 16
map_output_capacity_divisor = 16
reduce_input_context_divisor = 8
reduce_output_capacity_divisor = 4
reduce_output_group_balance_divisor = 2
reduce_fan_in_divisor = 2
output_escalation_multiplier = 2
tokens_per_byte_numerator = 1
tokens_per_byte_denominator = 3
```

Ces nombres de la section `digest_budget_ratios` sont des ratios génériques de départ, pas des capacités de modèle. Ils sont stockés par profil après sa première sauvegarde. Aucun modèle n'est reconnu par son nom pour lui attribuer une capacité implicite.

Le budget actif est dérivé de la capacité de contexte, de la capacité de sortie et des ratios du profil. La formule estime le prompt complet (consignes, contenu et schéma), estime la sortie attendue depuis le contenu avec `single_shot_output_compression_divisor`, puis choisit le mode one-shot seulement si les budgets d'entrée et de sortie sont tous deux suffisants. Sinon, elle utilise Map-Reduce. Les budgets Map, l'overlap, les budgets d'entrée/sortie Reduce, le fan-in et les plafonds d'escalade sont calculés à partir des mêmes capacités et ratios. L'estimateur de tokens repose sur `tokens_per_byte_numerator` / `tokens_per_byte_denominator` configurables par profil ; il s'agit d'une estimation prudente, pas d'un tokenizer exact. Les budgets et valeurs estimées sont inclus dans le manifeste du run pour audit.

À titre d'illustration uniquement, avec un profil déclarant 1 048 576 tokens de contexte et 65 536 tokens de sortie et les ratios génériques initiaux, Nemo calcule : réserve de contexte 4 096 ; entrée/sortie initiales one-shot 32 768/32 768 ; entrée Map 32 768, overlap 2 048, sortie Map 4 096 ; entrée Reduce 131 072, sortie initiale Reduce 16 384 et fan-in 4. Les plafonds de retry sont ensuite bornés par la capacité de sortie et le contexte réellement restant. Ces résultats ne sont pas stockés comme constantes : ils sont recalculés à partir de chaque profil.

Pour migrer ou mettre à jour un profil :

```bash
nemo config providers set-model-limits <profile-id> \
  --max-context-tokens <capacity> \
  --max-output-capacity-tokens <capacity>

nemo config providers set-digest-ratios <profile-id> \
  --single-shot-output-compression-divisor <ratio> \
  --map-input-context-divisor <ratio> \
  --reduce-input-context-divisor <ratio> \
  --reduce-output-capacity-divisor <ratio>

nemo config providers list
```

La première commande enregistre aussi les ratios par défaut chargés pour les profils historiques qui en étaient dépourvus. `set-digest-ratios` n'est nécessaire que pour personnaliser ces ratios. Les valeurs de capacité doivent provenir de la documentation du modèle effectivement configuré chez le fournisseur ; Nemo ne les devine pas. Les profils fallback doivent déclarer leurs propres capacités et disposer de budgets calculés suffisants pour accepter les requêtes du profil principal. Ils conservent leur propre ratio de tokenisation pour la réservation TPM ; les capacités et budgets dérivés de chaque route sont validés avant de permettre le fallback.

Le paramètre historique `digest.max_output_tokens` dans `defaults.toml` n'est plus utilisé. Il peut être supprimé après migration avec `nemo config defaults reset digest.max_output_tokens`. Les limites de contexte et de sortie doivent être renseignées séparément pour chaque profil avec `set-model-limits`. Les ratios sont déjà initialisés par défaut lors de la sauvegarde du profil ; `set-digest-ratios` sert uniquement à les personnaliser.

En cas de `MAX_TOKENS`, one-shot, Map et Reduce augmentent le budget de sortie selon `output_escalation_multiplier`, sans dépasser la capacité déclarée par le profil. Les tentatives restent persistées séparément. Un plan Reduce déjà créé reste immuable ; si son groupe reste tronqué au plafond déclaré, le run échoue explicitement. La création automatique d'un plan Reduce versionné plus petit n'est pas encore implémentée ; voir les limites dans le [guide des budgets adaptatifs](./digest-adaptive-budget.md).

## Exécution d'un digest

Prépare d'abord les sources puis lance une génération avec le profil utilisateur sélectionné :

```bash
nemo digest prepare <session-ref>
nemo digest run <session-ref>
# ou sélectionner explicitement un profil et un paquet préparé
nemo digest run <session-ref> --provider claude --packet <packet-ref>
# choisir un profil local déjà déclaré et doté de ses propres capacités
nemo digest run <session-ref> --provider local
```

Le modèle est défini exclusivement dans le profil provider. Un modèle, son endpoint, ses capacités (`max_context_tokens`, `max_supported_output_tokens`) et ses ratios forment une seule configuration cohérente. L'option historique `--model` est refusée lorsqu'elle diffère du modèle du profil ; pour utiliser une autre cible, crée ou mets à jour un profil dédié et déclare ses propres capacités. Modifier le modèle ou l'endpoint via `providers add` invalide les anciennes capacités afin d'éviter de réutiliser des limites appartenant à une autre cible. Le dernier paquet préparé pour la séance est sélectionné par défaut, ou `--packet` permet de cibler un paquet immuable précis.

Chaque exécution crée un job `digest`, une tentative et un dossier `.nemo/digests/runs/<session-id>/run-<run-id>/` contenant `request.json`, `raw-response.json`, `digest.json` et `manifest.json`. La requête enregistrée ne contient aucun secret. Le digest est validé localement, mais reste `needs_review`; il n'est jamais adopté automatiquement. Les réponses invalides sont conservées avec leur manifeste d'échec et le job passe à l'état `failed`.

Les preuves sur PDF doivent référencer une page existante, celles d'une transcription approuvée un intervalle réellement couvert, et celles d'un texte non paginé un extrait exact de la ressource.


## Revue humaine et adoption des notes

La sortie générée ne devient jamais une note approuvée automatiquement. Utilise le run affiché par `nemo digest run` :

```bash
# Afficher le digest, les sources et les états de revue
nemo review <run-ref>

# Approuver ou rejeter un élément
nemo review <run-ref> approve <item-id>
nemo review <run-ref> reject <item-id> --reason "preuve insuffisante"

# Corriger son contenu ; la correction doit ensuite être approuvée
nemo review <run-ref> edit <item-id> --content "Définition corrigée"
nemo review <run-ref> edit <formula-id> --latex "\\hat{y} = \\beta_0 + \\beta_1 x" --explanation "La pente est estimée depuis les observations."
nemo review <run-ref> approve <item-id>

# Adopter uniquement les éléments approuvés
nemo review <run-ref> adopt
```

Chaque action produit `reviews/revision-NNNNNN.json` dans le dossier du run. Un snapshot contient l'état complet des décisions modifiées jusqu'à cette révision, l'empreinte du digest source et l'empreinte du snapshot précédent. Les chemins et identifiants d'éléments sont contrôlés à la relecture. L'artefact IA `digest.json` n'est jamais modifié.

L'adoption produit `academic-years/<année>/courses/<cours>/sessions/<séance>/notes/digest-<run>-r<revision>.md`. Le fichier ne contient que les éléments `approved`, leurs références et métadonnées de séance. Une répétition de la même adoption vérifie le contenu existant et réindexe la même note ; un contenu différent au même chemin est refusé, jamais écrasé. Une nouvelle décision de revue crée une nouvelle révision et donc une nouvelle note versionnée.

La comparaison des runs est disponible avec `nemo runs diff <run-ref>`. Elle compare le run choisi au précédent run réussi de la même séance, rapproche les éléments par ID exact et mesure l'évolution des sources citées et des preuves. Elle est en lecture seule ; les différences d'ID ne sont pas rapprochées par similarité textuelle.

## Chaîne de fallback multi-profils

Un profil peut référencer une liste ordonnée de profils alternatifs. Le fallback est déclenché uniquement après épuisement du retry du profil courant et pour les erreurs reconnues comme admissibles : timeout, transport, HTTP 408/425/429/500/502/503/504 et erreurs d'authentification/autorisation 401/403. Les erreurs HTTP 400, 404, les requêtes invalides, les réponses JSON invalides et les preuves invalides ne déclenchent pas de bascule.

Chaque route conserve son propre modèle, son endpoint, sa politique de retry et son identifiant de profil. Les prompts sont réutilisés, mais le champ `model` de la requête est remplacé par le modèle de la route appelée. L'identifiant du profil effectivement utilisé est ajouté à chaque réponse et aux index Map/Reduce ; les secrets et corps d'erreur ne sont jamais ajoutés aux journaux de fallback.

Pour que la planification reste sûre, **tous les profils d'une chaîne fallback doivent déclarer `max_context_tokens` et `max_supported_output_tokens`**. Chaque profil doit également calculer des budgets compatibles avec ceux de la route principale pour les modes one-shot, Map et Reduce. Ces limites sont des déclarations explicites de l'utilisateur, pas une découverte automatique par Nemo.

Exemple :

```toml
schema_version = 1
default_provider = "openai-main"

[[providers]]
id = "openai-main"
kind = "openai"
model = "gpt-model"
max_context_tokens = 128000
max_supported_output_tokens = 4096
fallback_profiles = ["gemini-backup", "ollama-local"]

[[providers]]
id = "gemini-backup"
kind = "gemini"
model = "gemini-model"
max_context_tokens = 32768
max_supported_output_tokens = 4096

[[providers]]
id = "ollama-local"
kind = "ollama"
model = "qwen-local"
max_context_tokens = 16384
max_supported_output_tokens = 4096
```

La même configuration peut être créée via la CLI : ajouter les profils, déclarer explicitement les deux capacités de chaque modèle avec `set-model-limits` (cette commande préserve les ratios, le runtime et les réglages de retry), puis définir la chaîne ordonnée :

```bash
nemo config providers add openai-main --kind openai --model gpt-model
nemo config providers add gemini-backup --kind gemini --model gemini-model
nemo config providers add ollama-local --kind ollama --model qwen-local
nemo config providers set-model-limits openai-main --max-context-tokens 128000 --max-output-capacity-tokens 4096
nemo config providers set-model-limits gemini-backup --max-context-tokens 32768 --max-output-capacity-tokens 4096
nemo config providers set-model-limits ollama-local --max-context-tokens 16384 --max-output-capacity-tokens 4096
nemo config providers set-fallbacks openai-main --fallback gemini-backup --fallback ollama-local
nemo config providers use openai-main
```

Sans option `--fallback`, `set-fallbacks` efface la chaîne. `set-model-limits` enregistre également les ratios Digest génériques par défaut dans le profil lorsqu'ils manquaient ; `set-digest-ratios` permet de les personnaliser. Une référence absente, un cycle, un doublon, une capacité non déclarée ou des budgets fallback insuffisants invalident la modification. Les credentials des profils secondaires sont résolus indépendamment ; un profil dont le credential n'est pas disponible est ignoré et n'empêche pas le profil suivant d'être essayé.

Le manifeste conserve les profils configurés, les profils qui ont effectivement répondu et les compteurs d'appels/retries/bascules. En mode Map-Reduce, `response_index.json` associe chaque unité au profil, fournisseur et modèle effectivement utilisés. Le digest final reste `needs_review`.


## Limites runtime RPM/TPM, concurrence et cooldown

Les profils peuvent déclarer des limites explicites dans leur configuration `runtime`.
Nemo ne déduit jamais les quotas commerciaux d'un fournisseur. Les valeurs RPM/TPM
restent donc absentes tant que l'utilisateur ne les configure pas ; la concurrence
maximale vaut 1 par défaut.

Exemple de configuration :

```bash
nemo config providers set-runtime openai-main \
  --rpm 60 --tpm 90000 --concurrency 2 \
  --cooldown-base-seconds 30 --cooldown-max-seconds 300

# Retirer un quota sans modifier les autres paramètres
nemo config providers set-runtime openai-main --clear-rpm
```

RPM et TPM utilisent une fenêtre glissante de 60 secondes. L'estimation de tokens
réserve les prompts système/utilisateur, le schéma JSON et la sortie maximale ; elle
utilise le ratio de tokenisation enregistré dans le profil actif, puis n'est jamais diminuée lorsque le fournisseur expose un usage réel plus élevé. Chaque tentative HTTP consomme une
entrée RPM/TPM. La concurrence est appliquée par profil.

Après épuisement des retries, une défaillance de transport, d'authentification ou
d'un statut HTTP admissible active un cooldown exponentiel borné par la configuration.
Un `Retry-After` reconnu est respecté jusqu'à 24 heures. Le gestionnaire est partagé
par le processus Nemo ; il n'est pas persisté entre deux exécutions du programme.
