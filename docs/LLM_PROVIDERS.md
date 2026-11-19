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

Les fournisseurs compatibles OpenAI utilisent volontairement le mode JSON portable ; Nemo contrôle toujours localement le schéma et les références de preuve. Les adaptateurs qui prennent nativement en charge JSON Schema transmettent également une version normalisée du schéma au serveur. Les traductions tiennent compte des différences de dialecte (par exemple les champs obligatoires/nullable du mode strict et le format `responseFormat.text` de Gemini). Les contraintes métier non portables restent vérifiées localement par `DigestDraft` après réception. Un service tiers n'est pas rendu compatible par son seul nom ou parce qu'il accepte du texte : il doit respecter le protocole sélectionné. Un fournisseur avec une API propriétaire différente nécessitera un adaptateur supplémentaire implémentant `LlmProvider`, sans modification du domaine.

## Configuration CLI

Les profils sont sauvegardés dans le répertoire de configuration utilisateur (`providers.toml`), pas dans `nemo-vault.toml`. `nemo setup` peut configurer le vault et le profil, puis proposer une saisie masquée de la clé pour l'enregistrer dans le trousseau ; hors mode interactif, ou pour la mise à jour ultérieure, utilise la commande dédiée :

```bash
nemo config providers add <id> --kind <type> --model <model-id>   [--base-url <https-url>] [--api-key-env <ENV_NAME>] [--default]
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
nemo config providers add local --kind ollama --model gemma4:e2b
nemo config providers add llama --kind llama-cpp --model local-model   --base-url http://127.0.0.1:8080/v1
```

Pour Gemini, un parcours complet avec enregistrement masqué dans le trousseau est :

```bash
nemo config providers add gemini-main --kind gemini --model gemini-flash-latest --default
nemo config providers set-credential gemini-main
```

Les clés API ne sont pas des arguments de commande et aucun champ de profil n'accepte une valeur secrète. `--api-key-env` ne stocke que le **nom** de la variable, par exemple `GEMINI_API_KEY`, jamais la valeur de la clé. Le résolveur consulte d'abord le trousseau système (Secret Service sous Linux), puis cette variable d'environnement en repli. `nemo config providers set-credential <id>` saisit le secret de façon masquée, demande une confirmation et le stocke dans le trousseau ; `remove-credential` le supprime. Le secret reste uniquement en mémoire pendant les appels. Gemini utilise l'en-tête `x-goog-api-key` plutôt qu'un paramètre d'URL afin de ne pas exposer la clé dans les journaux d'accès.

Les endpoints distants doivent utiliser HTTPS. HTTP n'est accepté que pour les hôtes loopback (`localhost`, `127.0.0.1`, `::1`) utilisés par les runtimes locaux. Les redirections HTTP sont désactivées pour empêcher le transfert accidentel d'une clé vers un autre hôte. Les corps de réponse sont bornés ; les corps d'erreur ne sont pas recopiés dans les erreurs Nemo afin de ne pas exposer d'éventuels secrets renvoyés par un gateway.

Les erreurs HTTP sont classées sans exposer le corps fournisseur : `503/502/504` signifie une indisponibilité temporaire, `429` un quota ou une limite de débit, `401/403` un problème d'identification ou d'autorisation, et `404` un modèle ou endpoint inexistant. Après une erreur temporaire, attend quelques instants puis relance explicitement `nemo digest run` ; Nemo ne relance pas automatiquement les appels payants.

## Contrat de transport

- Timeouts de connexion et de requête bornés à la valeur du profil.
- Pas de retry automatique : une nouvelle génération peut coûter des crédits ou consommer des ressources locales ; le retry sera orchestré par un job explicite.
- Les réponses brutes JSON, l'alias de modèle demandé et les compteurs de tokens disponibles sont rendus au niveau du contrat commun pour audit.
- Le contenu généré reste un brouillon. `ProviderAdapter` ne l'approuve pas et ne remplace pas la validation de `DigestDraft` ni la revue humaine.
- La capacité `json_schema` est annoncée selon le protocole utilisé. Pour `openai-compatible`, seul le JSON mode est présumé portable et le schéma complet est contrôlé localement.
- Le streaming n'est pas implémenté par cet adaptateur synchrone ; les capacités l'indiquent explicitement.
- Pour Gemini GenerateContent, la sortie JSON utilise `generationConfig.responseFormat.text` avec `mimeType: APPLICATION_JSON` et le schéma JSON normalisé. La clé est envoyée dans `x-goog-api-key`, jamais dans l'URL.

## État d'implémentation

- Patch 015 : port `LlmProvider`, contrat de génération structurée, validation des sorties et des preuves du digest.
- Patch 016 : profils, registre utilisateur, sélection par défaut, validation d'endpoint et résolution des secrets par environnement.
- Patch 017 : adaptateurs HTTP Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp ; tests de protocole via serveur HTTP local simulé.
- Patch 018 : orchestration `nemo digest run`, création d'un job `digest` et d'un run SQLite, stockage immuable de la requête, de la réponse brute, du digest validé et du manifeste. La sortie passe la validation locale des preuves avant d'être marquée `needs_review`.
- Patch 020 : revue humaine versionnée (`show`, `approve`, `reject`, `edit`) et adoption idempotente des seuls éléments approuvés en notes Markdown indexées. Les snapshots JSON sont append-only et chaînés par SHA-256 ; le manifeste des nouveaux runs enregistre aussi le SHA-256 du digest et la revue refuse un artefact modifié. Les anciens manifests sans empreinte restent lisibles pour compatibilité. Le digest et les réponses brutes restent immuables.
- Patch 027 : comparaison en lecture seule des runs digest avec `nemo runs diff`.
- Patch 070 : trousseau keyring/Secret Service, saisie masquée, suppression et repli contrôlé vers la variable d'environnement.
- À valider sur la machine cible : présence/configuration du service Secret Service et connectivité réelle vers le fournisseur/modèle choisi. Nemo ne fait pas de test réseau pendant `setup`.

La configuration d'un profil ne garantit pas la disponibilité distante du service ou la validité du modèle. La vérification effective a lieu au premier appel explicite ; aucune commande de test de connectivité dédiée n'est encore disponible.

## Exécution d'un digest

Prépare d'abord les sources puis lance une génération avec le profil utilisateur sélectionné :

```bash
nemo digest prepare <session-ref>
nemo digest run <session-ref>
# ou sélectionner explicitement un profil et un paquet préparé
nemo digest run <session-ref> --provider claude --model claude-model --packet <packet-ref>
# choisir un autre modèle pour un run local sans modifier le profil enregistré
nemo digest run <session-ref> --provider local --model gemma4:e2b
```

Le modèle par défaut est défini dans le profil via `nemo config providers add`. L'option explicite `--model` peut le remplacer pour un seul run, sans modifier le profil enregistré ; le modèle effectivement utilisé reste inscrit dans les métadonnées et le manifeste du run. Le dernier paquet préparé pour la séance est sélectionné par défaut, ou `--packet` permet de cibler un paquet immuable précis.

Chaque exécution crée un job `digest`, une tentative et un dossier `.nemo/digests/runs/<session-id>/run-<run-id>/` contenant `request.json`, `raw-response.json`, `digest.json` et `manifest.json`. La requête enregistrée ne contient aucun secret. Le digest est validé localement, mais reste `needs_review`; il n'est jamais adopté automatiquement. Les réponses invalides sont conservées avec leur manifeste d'échec et le job passe à l'état `failed`.

Les preuves sur PDF doivent référencer une page existante, celles d'une transcription approuvée un intervalle réellement couvert, et celles d'un texte non paginé un extrait exact de la ressource.


## Revue humaine et adoption des notes (Patch 020)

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
