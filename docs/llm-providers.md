# Fournisseurs IA — architecture multi-provider

Nemo accède aux modèles de langage uniquement par le moteur `nemo-ai` (voir
[Moteur IA `nemo-ai`](./nemo-ai-engine.md)). Un **profil fournisseur** décrit
une cible précise : protocole, endpoint, modèle, capacités déclarées, ratios de
budget, politique de retry, quotas locaux et chaîne de fallback. Aucun type
d'API fournisseur n'entre dans `nemo-domain`, les schémas d'artefacts ou les
contrats de digest.

Parcours typique :

```bash
# 1. Déclarer un profil et ses capacités, puis son identifiant
nemo config providers add claude --kind anthropic --model <model-id> --default
nemo config providers set-model-limits claude --max-context-tokens <tokens> --max-output-capacity-tokens <tokens>
nemo config providers set-credential claude

# 2. Vérifier les budgets calculés et la source de l'identifiant
nemo config providers inspect claude
nemo config providers credential-status claude

# 3. Utiliser le profil (par défaut, ou explicitement avec --provider)
nemo digest run <session-ref>
nemo topics suggest <session-ref> --provider claude
```

## Protocoles intégrés

| Type de profil | Protocole | Utilisation |
|---|---|---|
| `anthropic` | Anthropic Messages (`/v1/messages`) | Claude et services implémentant réellement l'API Messages |
| `gemini` | Gemini `generateContent` | API Google Gemini |
| `openai` | OpenAI Chat Completions avec JSON Schema | API officielle OpenAI |
| `openai-compatible` | Chat Completions, JSON mode par défaut | Services tiers compatibles, notamment gateways et serveurs auto-hébergés |
| `ollama` | Ollama `/api/chat` avec champ `format` JSON Schema ; `options.num_ctx` = contexte déclaré du profil | Runtime local Ollama |
| `llama-cpp` | Chat Completions avec JSON Schema | `llama-server` local |

Pour `ollama`, Nemo envoie la fenêtre déclarée (`max_context_tokens`) dans
`options.num_ctx` : sans elle, Ollama applique le contexte par défaut de son
serveur, souvent plus petit que celui du modèle, et tronque l'entrée sans
erreur. Ollama réserve la mémoire de toute la fenêtre : déclare celle que ta
machine peut charger, pas forcément le maximum du modèle. `nemo setup` la demande
et donne la même valeur à la sortie maximale, puisqu'un serveur local génère
jusqu'à remplir sa fenêtre ; à la main, `set-model-limits` avec la même valeur
pour `--max-context-tokens` et `--max-output-capacity-tokens`.

Choisir la fenêtre pour le digest : un digest relit toutes les sources, et chaque appel renvoie les instructions fixes de Nemo (environ 3 800 jetons). Sur une fenêtre de 32 000 jetons ou moins, un cours de quelques dizaines de milliers de jetons demande des centaines d'appels, que `nemo digest plan` compte et que `nemo digest run` signale puis soumet à ton accord (voir [Budgets adaptatifs](./digest-adaptive-budget.md#charge-dun-digest)). Les petits modèles locaux conviennent mieux à la compaction et à la transcription qu'au digest : pour le digest, prends un profil à plus grande fenêtre (`--provider`) ou déclare la vraie fenêtre du modèle (`set-model-limits`).

Un profil `openai-compatible` qui vise l'API `/v1` d'Ollama ne transmet pas
`num_ctx` : cette API n'expose pas ce réglage, et Ollama applique
`OLLAMA_CONTEXT_LENGTH` ou le `PARAMETER num_ctx` du Modelfile, souvent plus
petit que la fenêtre déclarée, en tronquant sans erreur. Préfère `--kind ollama`.

Les fournisseurs compatibles OpenAI utilisent par défaut le mode JSON portable
(schéma dans le prompt) ; le champ de profil `structured_output_mode`
(`protocol_default`, `json_schema`, `json_object`) permet de déclarer
`json_schema` lorsque l'endpoint le prend réellement en charge. Les adaptateurs
JSON Schema transmettent une version normalisée du schéma, en tenant compte des
différences de dialecte (champs obligatoires/nullable du mode strict, champs
`responseMimeType` et `responseJsonSchema` de Gemini). Dans tous les cas, Nemo
revalide localement le schéma, les références de preuve et les contraintes
métier avant de checkpointer un résultat. Le détail par adaptateur est dans
[`crates/nemo-ai/README.md`](../crates/nemo-ai/README.md#contrats-des-adaptateurs-structurés).

Un service tiers n'est pas rendu compatible par son seul nom ou parce qu'il
accepte du texte : il doit respecter le protocole sélectionné. Une API
propriétaire différente nécessite un adaptateur supplémentaire dans `nemo-ai`,
sans modification du domaine.

## Configuration CLI

Les profils sont sauvegardés par `nemo-ai` dans le répertoire de configuration
utilisateur, sous `ai/providers.toml`, pas dans `nemo-vault.toml`. Tant que
`ai/providers.toml` n'existe pas, un ancien `providers.toml` situé à la racine de
ce répertoire est lu à sa place, puis recopié sous le nouveau nom à la première
modification ; le fichier historique n'est jamais modifié ni supprimé. Dans un terminal, `nemo setup` (ou seulement `nemo setup --section ai`)
configure un fournisseur pas à pas, avec les commandes ci-dessous ; hors mode
interactif, ou pour la mise à jour ultérieure, utilise-les directement :

```bash
nemo config providers add <id> --kind <type> --model <model-id> [--base-url <url>] [--allow-insecure-http | --https-only] \
  [--api-key-env <ENV_NAME> | --no-api-key-env] [--timeout-seconds <s>] [--temperature <t>] \
  [--max-context-tokens <tokens>] [--max-supported-output-tokens <tokens>] [--default]
nemo config providers list
nemo config providers inspect <id>
nemo config providers set-capabilities <id> --capability <capacité> [--capability …]
nemo config providers defaults show
nemo config providers defaults set <capacité> <id>
nemo config providers defaults clear <capacité>
nemo config providers remove <id>
```

Exemples :

```bash
nemo config providers add claude --kind anthropic --model claude-model --api-key-env ANTHROPIC_API_KEY
nemo config providers add gemini --kind gemini --model gemini-model --api-key-env GEMINI_API_KEY
nemo config providers add openai --kind openai --model gpt-model --api-key-env OPENAI_API_KEY --default
nemo config providers add openrouter --kind openai-compatible --model model-id --base-url https://openrouter.example/api/v1 --api-key-env OPENROUTER_API_KEY
nemo config providers add omniroute-best --kind openai-compatible --model best-model --base-url http://omniroute.me/v1 --allow-insecure-http
nemo config providers add local --kind ollama --model gemma4:e2b
nemo config providers add llama --kind llama-cpp --model local-model --base-url http://127.0.0.1:8080/v1
```

### Capacités et profil par défaut

Un profil déclare les capacités qu'il sait remplir : `text_generation`,
`decision`, `transcription`, `embeddings`. `providers add --capability
<capacité>` (option répétable) les fixe à la création, `providers
set-capabilities <id> --capability …` les remplace ensuite. La capacité
`transcription` n'est acceptée que pour un protocole qui transcrit l'audio
(Gemini). La colonne « Capacités » de `nemo config providers list` affiche les
capacités de chaque profil, « Défaut pour » celles dont il est le défaut.

Le profil par défaut se choisit **par capacité**, jamais par fonctionnalité :

```bash
nemo config providers defaults show                         # capacité → profil, origine, profils compatibles
nemo config providers defaults set text_generation gemini-main
nemo config providers defaults set transcription gemini-audio
nemo config providers defaults clear decision
```

`providers add --default` fait du profil le défaut de chacune de ses capacités.
Chaque fonctionnalité déclare la capacité dont elle a besoin et reçoit son
défaut ; la CLI ne construit aucun adaptateur. Le profil est choisi dans cet
ordre :

1. `--provider` de la commande, refusé s'il ne déclare pas la capacité ;
2. le profil par défaut de la capacité ;
3. l'unique profil qui déclare la capacité, s'il n'y en a qu'un ;
4. sinon une erreur demande de choisir un défaut.

| Fonctionnalité | Capacité | Réglages appliqués à toutes les routes |
|---|---|---|
| `nemo digest plan`, `estimate`, `run` | `text_generation` | `digest.temperature`, `digest.timeout_seconds` (fallbacks compris) |
| `nemo questions generate` | `text_generation` | ceux de chaque profil |
| `nemo topics suggest` | `text_generation` | ceux de chaque profil |
| `nemo compact run` | `text_generation` | ceux de chaque profil |
| `nemo transcribe` (moteur `remote`) | `transcription` | ceux du profil ; voir [asr.md](asr.md#moteur-distant) |

`nemo config asr remote set-provider <id>` est le raccourci de `defaults set
transcription <id>`. Les profils de secours restent propres à chaque profil
(`set-fallbacks`) : une chaîne ne garde que les profils qui déclarent la
capacité demandée.

Avant cette organisation, un profil sans capacité déclarée ne faisait que de la
génération de texte, et un défaut unique valait pour tout. Nemo lit l'ancienne
configuration en la migrant : chaque profil sans capacité
reçoit `text_generation`, l'ancien défaut unique devient le défaut de
`text_generation`, et les anciens choix par fonctionnalité de `defaults.toml`
(`digest.provider`, `asr.remote.provider`, `compaction.*.provider`) sont retirés
— `digest.provider` et `asr.remote.provider` deviennent les défauts de
`text_generation` et de `transcription` quand ces capacités n'en avaient pas.
Un message indique chaque changement.

`--model` n'est accepté que s'il est identique au modèle du profil sélectionné :
un modèle, son endpoint, ses capacités et ses ratios forment une seule
configuration. Pour cibler un autre modèle, crée un profil dédié et
sélectionne-le avec `--provider`. `providers add` sur un profil existant garde
ses réglages : une option omise ne change rien. Quand le type, l'adresse ou le
modèle change (par `providers add`, une connexion qui change d'adresse, ou
`connections attach` vers une autre adresse), les valeurs qui décrivaient
l'ancienne cible sont remises à zéro, et la commande les nomme : capacités,
fenêtre de contexte, entrée et sortie maximales, contrat du modèle,
tarification, mode de sortie structurée, valeurs et quotas rafraîchis. Restent
les nouvelles tentatives, les secours, le délai, la température, les ratios, la
politique d'exécution et les quotas saisis à la main. Le default
historique `digest.model` est obsolète et bloque le Digest s'il diffère du
modèle du profil ; supprime-le avec
`nemo config defaults reset digest.model`.

`--no-fallback` (alias `--primary-only`), disponible sur `digest run`,
`digest resume` et `questions generate`, limite la route au profil principal ;
ses propres retries restent actifs.

Si un profil n'a pas d'identifiant, l'erreur se termine par la commande
`nemo config providers set-credential <id>` à exécuter (pour chaque profil de la
chaîne écarté faute d'identifiant).

### Transport HTTP

Par défaut, les endpoints distants doivent utiliser HTTPS ; HTTP reste accepté sans option pour les hôtes loopback (`localhost`, `*.localhost`, `127.0.0.1`, `::1`). Pour un endpoint HTTP supplémentaire explicitement considéré comme fiable (par exemple un reverse proxy sur un réseau local maîtrisé), ajoute `--allow-insecure-http` à `providers add` (alias `--force-http`). Cette dérogation est enregistrée dans le profil (`ai/providers.toml`) sous `allow_insecure_http` et n'affecte aucun autre fournisseur. Elle ne doit être utilisée que sur un réseau de confiance : **HTTP ne chiffre ni les prompts et réponses, ni les en-têtes d'authentification contenant la clé API**. Un reverse proxy ne chiffre pas le tronçon client→proxy lorsqu'il est appelé en HTTP. Préfère HTTPS avec un certificat reconnu dès que possible. `nemo setup` n'a pas cette option : enregistre d'abord le serveur avec `nemo config providers connections add`, puis crée le profil avec `nemo config providers add --connection`, ou laisse `nemo setup --section ai` poser la question pour un serveur du réseau local. Pour revenir au comportement strict, mets à jour le profil avec `--https-only` (son endpoint doit alors être HTTPS ou loopback).

Une mise à jour qui omet `--allow-insecure-http` ou `--api-key-env` garde l'autorisation HTTP et la variable de clé du profil tant que son type et son adresse effective ne changent pas. Accordées à un service, elles ne suivent jamais vers une autre adresse : si la commande change le type ou l'adresse, Nemo les retire, le signale (champ `dropped_target_settings` en JSON) et il faut les redonner pour la nouvelle cible. `--https-only` et `--no-api-key-env` les retirent explicitement, sans changer d'adresse.

Les redirections HTTP sont désactivées pour empêcher le transfert accidentel d'une clé vers un autre hôte. Une redirection refusée cite sa cible sans requête ni identifiants, et `providers models`, `test` et `refresh` disent quoi corriger : l'adresse de la connexion pour un profil rattaché, celle du profil sinon, ou `--base-url`. Les corps de réponse sont bornés ; les corps d'erreur ne sont pas recopiés dans les erreurs Nemo afin de ne pas exposer d'éventuels secrets renvoyés par un gateway.

### Secrets

Pour un profil distant dont l'utilisation est autorisée par les conditions du fournisseur, le parcours générique est :

```bash
nemo config providers add <profile-id> --kind <provider-kind> --model <model-id>
nemo config providers set-credential <profile-id>
nemo config providers credential-status <profile-id>
```

Les clés API ne sont pas des arguments de commande et aucun champ de profil n'accepte une valeur secrète. `--api-key-env` ne stocke que le **nom** d'une variable d'environnement, jamais la valeur du secret. Le résolveur consulte d'abord le trousseau système (Secret Service sous Linux), puis cette variable en repli. `set-credential` saisit le secret de façon masquée, demande une confirmation, l'enregistre puis vérifie sa relecture ; `credential-status` diagnostique la source disponible sans révéler la valeur. `remove-credential` supprime le secret d'un profil, `remove-all-credentials` toutes les clés de Nemo, après un aperçu (voir plus bas) ; `rebind-credential` garde une clé pour la nouvelle adresse de son profil (voir plus bas) ; `providers remove` garde la clé du profil dans le trousseau et le signale (`--with-credential` la retire aussi). `remove-credential`, pour un profil comme pour une connexion, retire aussi la clé laissée par un profil ou une connexion déjà supprimé, et `nemo doctor` liste ces clés restées sans propriétaire, sans ouvrir le trousseau. La clé n'est chargée en mémoire que pour les appels.

Sans trousseau joignable (session SSH, WSL, conteneur, serveur sans service de secrets), `credential-status`, `doctor`, `models`, `test`, `refresh` et l'aide affichée après l'échec d'une commande IA en donnent la cause et proposent la variable d'environnement qui le remplace, avec la commande qui la déclare ; `set-credential` le signale avant de demander la clé. Un profil dont la clé est illisible est écarté comme un profil sans clé : ses profils de repli servent encore. En JSON, `keyring_failure` classe la panne : `unavailable` (aucun service ne répond), `locked` (verrouillé ou accès refusé), `ambiguous` (entrées en double), `corrupt`, `invalid` ou `other`.

### Connexions partagées : une clé pour plusieurs profils

Un même compte sert souvent plusieurs modèles. Une **connexion** porte ce qui
leur est commun : le type, l'adresse et la clé. Les profils qui s'y rattachent
n'ont plus de clé propre ; ils lisent celle de la connexion.

```bash
nemo config providers connections add google --kind gemini
nemo config providers connections set-credential google        # saisie masquée, une seule fois
nemo config providers add gemini-flash --connection google --model <modèle>
nemo config providers add gemini-pro --connection google --model <autre-modèle>
nemo config providers connections list                         # clé, adresse, profils rattachés
```

| Commande | Effet |
|---|---|
| `connections add <id> --kind <type> [--base-url] [--api-key-env \| --no-api-key-env] [--allow-insecure-http \| --https-only]` | crée ou met à jour la connexion ; une option omise garde sa valeur, sauf variable de clé et autorisation HTTP, qui ne suivent pas vers une autre adresse. Ses profils suivent la nouvelle adresse, après confirmation (`--yes` hors terminal) : ils perdent les valeurs de l'ancienne cible. Son type ne change plus tant qu'un profil l'utilise. |
| `connections set-credential <id> [--from-profile <profil>]` | enregistre la clé (saisie masquée), ou reprend celle qu'envoie un profil qui vise la même adresse (celle de sa connexion s'il est rattaché), sans la ressaisir |
| `connections attach <id> <profil>…` | rattache des profils existants du même type ; la clé propre d'un profil rattaché n'est plus lue, `providers remove-credential <profil>` la retire sans toucher à celle de la connexion |
| `connections detach <profil>… [--key own\|connection]` | détache des profils ; chacun garde l'adresse et reçoit la clé de la connexion. Une clé propre saisie pour cette adresse reste ; une clé propre saisie pour une autre, ou d'adresse inconnue, est remplacée (ou retirée si la connexion n'en a pas). Si sa clé propre et celle de la connexion valent toutes deux et diffèrent, Nemo demande laquelle garder ; hors terminal, `--key` est requis. |
| `connections remove-credential <id>` | retire la clé du trousseau, y compris celle d'une connexion déjà supprimée |
| `connections rebind-credential <id>` | garde la clé enregistrée pour l'adresse actuelle de la connexion, après confirmation |
| `connections remove <id>` | supprime une connexion inutilisée et sa clé |

Une connexion `openai-compatible` exige `--base-url`. Un serveur local (Ollama,
llama.cpp) n'a souvent qu'une adresse et pas de clé. Pour un profil rattaché,
`set-credential` et `rebind-credential` refusent d'agir et nomment la commande
de la connexion : modifier la clé par un seul profil la changerait pour tous.
`remove-credential <profil>` ne retire que la clé propre du profil, qu'il ne lit
plus, et laisse celle de la connexion.
`remove-all-credentials` retire toutes les clés de Nemo : celles des profils et
des connexions, celles restées après un retrait et, sous Linux et macOS, celles
d'anciennes versions trouvées dans le trousseau (le gestionnaire d'identifiants
Windows n'est pas parcouru). Il les liste d'abord, avec leur état, et ne retire
rien sans accord : `--yes` hors terminal, `--dry-run` pour seulement les voir.
Un échec sur une clé n'arrête pas les autres, mais la commande échoue et nomme
la clé. Sans service de secrets joignable (SSH, `sudo`, cron), l'aperçu le dit et
réussit, mais le retrait échoue : les clés d'une session de bureau y restent
peut-être. Les désinstalleurs s'arrêtent alors ; `--keep-credentials` les
laisse aller au bout en gardant les clés. Dans le trousseau, la clé d'une connexion vit sous
`connection:<id>`, celle d'un profil sous `provider:<id>` : les deux ne se
confondent jamais.

Rien ne change pour un profil sans connexion. Pour regrouper des profils qui
ont déjà chacun la même clé :

```bash
nemo config providers connections add google --kind gemini
nemo config providers connections set-credential google --from-profile gemini-flash
nemo config providers connections attach google gemini-flash gemini-pro gemini-lite
```

### Chaque clé reste liée à son adresse

Nemo note, dans `ai/credential-bindings.toml` (fichier privé, à côté de
`providers.toml`), l'adresse pour laquelle chaque clé du trousseau a été
saisie. Une clé n'est jamais envoyée à une autre adresse :

- quand le type ou l'adresse d'un profil ou d'une connexion change
  (`providers add`, `connections add`, `refresh`, `connections detach`…), la clé
  saisie pour l'ancienne est retirée du trousseau, et la commande l'annonce. Un
  profil supprimé puis recréé vers une autre adresse ne reprend pas l'ancienne
  clé ; un profil détaché ne reprend sa clé propre que si elle vaut pour
  l'adresse qu'il garde ;
- si le trousseau refuse ce retrait (verrouillé), la clé reste mais n'est plus
  lue : la commande le signale, et la modification suivante réessaie. Sans
  aucun service de secrets, rien n'est signalé : rien ne dit qu'une clé y
  existe, et elle est retirée dès que le trousseau répond ;
- si l'adresse a changé hors de Nemo (fichier modifié à la main), la clé n'est
  pas retirée mais refusée : `credential-status`, `doctor`, `models` et l'aide
  des commandes IA le disent. `set-credential` enregistre la clé de la nouvelle
  adresse ; si l'ancienne y vaut aussi (même compte sous un autre nom),
  `rebind-credential <profil>` (ou `connections rebind-credential <connexion>`)
  la garde, après confirmation ou avec `--yes`.

La variable d'environnement d'un profil reste toujours un recours. Une clé
enregistrée par une version antérieure est acceptée telle quelle, puis liée à
l'adresse de son profil à la première modification des fournisseurs.

Sous Linux, Nemo parle directement au service de secrets par D-Bus, sans bibliothèque système : ni le binaire ni sa compilation ne demandent de paquet D-Bus. L'accès aux clés requiert seulement une session D-Bus et un service de secrets actif et déverrouillé (GNOME Keyring, KWallet). Sans lui (SSH, WSL, conteneur, serveur), garde la clé dans une variable d'environnement (`--api-key-env`).

Vérifie toujours les conditions d'âge, les règles de confidentialité et les limites du fournisseur avant d'utiliser un adaptateur distant.

#### Sortie JSON des commandes de connexion

Avec `--json`, ces commandes ajoutent des champs au résultat. Ils ne servent qu'à l'automatisation : le texte affiché dit la même chose.

- `retargeted_profiles` (`connections add`) : identifiants des profils qui suivent la nouvelle adresse de la connexion.
- `target_changes` (`connections add`, `connections attach`) : une entrée par profil dont la cible (type, adresse, modèle) change, avec `profile`, `previous`, `target` et `reset`, la liste des valeurs remises à zéro (`capabilities`, `context_window`, `input_limit`, `output_limit`, `model_contract`, `refreshed_values`, `refreshed_quotas`, `pricing`, `structured_output_mode`).
- `dropped_transport` (`connections attach`) : phrases décrivant ce qu'un profil perd en se rattachant (sa variable de clé, son autorisation HTTP non chiffré), vides quand rien n'est perdu.
- `credential_cleanup` (`connections add`, `providers add`, `providers remove`, `nemo setup`) : `removed` (clés retirées du trousseau, avec `slot` et `base_url`), `kept` (clés que le trousseau a refusé de retirer, avec `failure` et `reason`) et `left` (clés restées sans propriétaire).
- `next_step` et `next_step_advice` (`connections add`) : la commande qui reste à lancer, et une phrase qui l'explique, par exemple garder la clé dans une variable d'environnement quand le trousseau est injoignable ; `null` quand rien n'est à faire.

### Configurer un fournisseur avec `nemo setup`

La section IA de `nemo setup` enchaîne les commandes publiques de cette page ;
chaque étape affiche celle qui fait la même chose à la main.

1. **Ton accès** : une clé d'API, un modèle local (Ollama, llama.cpp), ou pas
   encore de clé. Sans clé, Nemo décrit comment en créer une gratuite dans
   Google AI Studio et où lire les limites du niveau gratuit.
2. **La connexion** (`connections add`) : type, adresse si besoin, puis la clé :
   une variable d'environnement existante, ou une saisie masquée enregistrée dans
   le trousseau (`connections set-credential`). La clé n'est jamais affichée ni
   écrite dans un fichier. Une nouvelle adresse qui emmènerait des profils
   existants est d'abord confirmée, comme avec `connections add` ; un refus garde
   la configuration telle quelle. Quand le trousseau est hors d'atteinte, la
   saisie n'est pas proposée : Nemo indique la variable d'environnement à définir.
3. **Le modèle** (`providers models`) : les modèles que la clé voit, classés selon
   ce que le fournisseur publie (sortie maximale, fenêtre, date). Si la liste ne
   peut pas être lue, l'identifiant se saisit à la main.
4. **Le test** (`providers test`) : automatique pour un modèle local ; pour un
   fournisseur distant, le coût est annoncé et le test n'a lieu qu'après accord.
5. **Le profil** (`providers add --connection … --default`), complété par ce que le
   fournisseur publie (`providers refresh --no-probe`). Les quotas RPM, TPM et RPD
   ne sont pas tous publiés : Nemo indique la page du fournisseur qui les donne,
   et `providers set-runtime --rpm/--tpm/--rpd` les enregistre.

Rien n'est enregistré avant la dernière question : la liste et le test utilisent
la clé saisie sans la ranger, puis la connexion, le profil et son défaut
s'écrivent en une fois, et la clé rejoint le trousseau. Si une autre commande a
modifié entre-temps cette connexion ou ce profil, rien n'est écrit et `nemo setup
--section ai` est à relancer ; un nom de profil pris entre-temps en reçoit un
autre.

Hors terminal, ou avec `nemo setup --provider …`, `setup` ne contacte aucun
fournisseur : la disponibilité est constatée au premier appel explicite. Sur un
profil existant, `setup --provider` suit les règles de `providers add` : il garde
la variable de clé du profil tant que son adresse ne change pas (la variable
usuelle du type, `GEMINI_API_KEY` par exemple, ne sert qu'à la création), remet à
zéro les valeurs propres à l'ancien modèle ou à l'ancienne adresse, et refuse de
changer l'adresse d'un profil rattaché à une connexion.

### Découvrir et tester les modèles

Deux commandes interrogent un fournisseur sans rien enregistrer. Elles visent une
connexion (`--connection <id>`), un profil (`--profile <id>`), ou un type seul
(`--kind <type>`, avec `--base-url`, `--allow-insecure-http` et `--api-key-env` au
besoin ; sans variable, la clé est demandée par saisie masquée). `--api-key-env`
attend le nom d'une variable, comme pour un profil : une valeur qui n'en est pas un
nom est refusée sans être recopiée dans l'erreur, car c'est souvent la clé
elle-même.

```bash
# Modèles visibles avec la clé, et ce que le fournisseur en publie : gratuit
nemo config providers models --connection google
nemo config providers models --connection google --capability embeddings --search flash
nemo config providers models --kind ollama

# Une requête minimale, celle que Nemo enverrait ; le coût est annoncé avant tout envoi
nemo config providers test gemini-flash                      # modèle et capacités du profil
nemo config providers test --connection google --model <modèle> --capability transcription
```

`providers models` affiche pour chaque modèle la fenêtre de contexte, la sortie
maximale et trois colonnes de capacités : **oui** quand le fournisseur l'annonce,
**non** quand il l'exclut (ou que Nemo ne sait pas l'utiliser avec ce protocole),
**?** quand il ne dit rien. Nemo n'a aucun catalogue de modèles : ce qui n'est pas
publié reste inconnu, et seul un test le confirme. La colonne Profils nomme les
profils déjà configurés sur ce modèle, à la même adresse.

`providers test` envoie une requête par modèle et par capacité ; `decision` partage
le test de `text_generation`. Le test de génération impose une réponse JSON par
schéma, comme un vrai appel : un modèle qui répond sans respecter le format est
signalé. Le test d'embeddings rapporte la taille des vecteurs ; celui de
transcription envoie une seconde de silence (Gemini seulement). Résultats possibles :
disponible, quota épuisé pour le moment (le modèle est bien accessible), hors de
l'offre du compte (quota nul, crédit épuisé), clé refusée, modèle introuvable,
requête refusée (avec le code structuré du fournisseur, jamais le texte de sa
réponse), fournisseur indisponible.

Le verdict d'un test est dans chaque rapport (`reports[].outcome` avec `--json`,
colonne Résultat sinon) : la commande sort avec le code 0 et `"status": "ok"` même
quand aucun modèle ne répond, ces codes ne signalent qu'une erreur d'usage. Un
script lit donc `outcome`, pas le code de sortie.

Hors session interactive, ou avec `--json`, un test qui coûte exige `--yes`. Un test
sur un serveur local ne coûte rien et ne demande pas de confirmation ; le premier
appel charge le modèle en mémoire et peut prendre du temps.

Ce que chaque fournisseur publie, et ce que coûte un test :

| Type | Liste | Limites publiées | Capacités publiées | Quotas | Coût d'un test |
|---|---|---|---|---|---|
| `gemini` | `GET /models` | contexte et sortie | génération, embeddings ; transcription à tester | absents des réponses ; un refus 429 cite le quota épuisé | une requête du quota journalier du modèle |
| `anthropic` | `GET /v1/models` | contexte et sortie | génération ; réflexion, JSON natif, images | en-têtes par minute, lus par un test | requête facturée |
| `openai` | `GET /models` | aucune | aucune (identifiants seulement) | en-têtes par minute, lus par un test | requête facturée |
| `openai-compatible` | `GET /models` | selon le service | selon le service | en-têtes sans fenêtre commune, à confirmer | gratuit, quota ou facturé selon le service |
| `ollama` | `GET /api/tags`, puis `POST /api/show` | contexte maximal du modèle (affiché `≤ N`) | génération, embeddings, réflexion, images | aucun | aucun |
| `llama-cpp` | `GET /v1/models`, puis `GET /props` | fenêtre servie (`-c`), reprise comme sortie | images, audio | aucun | aucun |

Précisions par fournisseur (le mode d'emploi de chacun, côté utilisateur, est dans
[Fournisseurs IA, un par un](./ai-provider-guides.md)) :

- **Gemini** : la liste ne dit pas quels modèles transcrivent l'audio : la colonne
  reste **?** jusqu'au test. Gemini ne publie pas ses quotas dans ses réponses ;
  relève RPM, TPM et RPD sur <https://aistudio.google.com/usage?tab=rate-limit>,
  puis reporte-les avec `nemo config providers set-runtime`. Un test qui tombe sur
  un quota épuisé en donne la valeur et précise s'il s'agit de l'offre gratuite.
  Clés : <https://aistudio.google.com/apikey>.
- **Anthropic** : la liste publie aussi le cycle de vie (arrêt annoncé, retiré). Les
  limites RPM et tokens par minute arrivent dans les en-têtes de chaque réponse : un
  test les affiche. Pas d'embeddings ni de transcription par cette API. Clés :
  <https://platform.claude.com/settings/keys> ; quotas :
  <https://platform.claude.com/usage/limits>.
- **OpenAI** : la liste ne donne que les identifiants. Fenêtre et sortie maximale se
  déclarent à la main (`set-model-limits`) d'après la documentation du modèle. Un
  test lit les limites par minute dans les en-têtes. Clés :
  <https://platform.openai.com/api-keys> ; quotas :
  <https://platform.openai.com/settings/organization/limits>.
- **Compatibles OpenAI** : Nemo lit quelques champs répandus quand le service les
  ajoute à sa liste : `context_length`, `context_window`, `max_context_length`,
  `max_model_len`, `top_provider`, `architecture`, `supported_parameters`, `pricing`
  (tarif nul : **gratuit**), `capabilities.completion_chat`, `type`. Les en-têtes
  `x-ratelimit-limit-*` sont affichés sans fenêtre : selon le service, ils comptent
  par minute ou par jour.
- **Ollama** : la fenêtre affichée, `≤ N`, est le maximum du modèle (celle de son
  entraînement) ; elle n'est jamais écrite dans un profil. Nemo envoie la fenêtre
  déclarée du profil (`num_ctx`), choisie selon la mémoire de la machine, voir
  plus haut. Un nom sans étiquette désigne `:latest`, comme pour Ollama.
- **llama.cpp** : quand le serveur sert un seul modèle, la fenêtre affichée est
  celle de son option `-c`, plus juste que celle de l'entraînement, et sert aussi
  de sortie maximale. Sans `/props`, la fenêtre d'entraînement que publie la liste
  est affichée `≤ N`, comme un maximum.
- **Détails des modèles Ollama** : la liste de `/api/tags` fait foi, tous ses
  noms sont gardés. Les détails (fenêtre, capacités) demandent une requête par
  modèle : Nemo en lit au plus 500, dans un délai de 60 s en tout
  (`ai.discovery.local_details_budget_seconds` dans `config/defaults.json`). Au-delà,
  les modèles restent listés sans détails (`details_skipped` en JSON) ; la liste
  n'est pas incomplète pour autant.
- **Listes incomplètes** : Nemo lit au plus 20 pages d'une liste distante. Une
  liste est aussi incomplète quand le fournisseur renvoie une
  page déjà lue ou annonce une suite (`has_more`) sans dire où la lire. Elle est
  alors marquée comme telle, avec sa raison (`truncation` en JSON :
  `page_limit`, `entry_limit`, `repeated_cursor`, `missing_cursor`) : un modèle
  qui n'y figure pas peut encore se choisir par son nom (« Saisir un autre
  modèle » dans `nemo setup`), et `refresh` ne le déclare pas disparu. Une page
  en erreur fait échouer toute la liste plutôt que d'en donner une partie.
- **Liste vide** : une clé qui ne voit aucun modèle est le plus souvent mal
  réglée (droits, projet) ; `refresh` ne déclare alors aucun modèle disparu.
- **Données bornées** : la liste vient d'un service tiers. Nemo en écarte les
  entrées dont l'identifiant serait refusé par un profil (vide, plus de 256
  caractères, espace ou caractère de contrôle ; pour Gemini, autre chose que
  lettres, chiffres, `-`, `_`, `.`, `:`) et les compte (`ignored` en JSON). Les
  noms affichés perdent séquences de terminal et caractères de contrôle et sont
  coupés à 128 caractères ; une liste garde au plus 10 000 modèles
  (`entry_limit` au-delà).

### Rafraîchir les profils

Les fournisseurs retirent des modèles, changent leurs limites et en publient de
nouveaux. `providers refresh` fait le point, uniquement quand tu le lances :

```bash
nemo config providers refresh --connection google --no-probe   # liste seule : gratuit
nemo config providers refresh --kind ollama                    # liste et tests des profils ollama
nemo config providers refresh --profile gemini-flash           # un profil (option répétable)
nemo config providers refresh                                  # tous les profils
```

Pour chaque compte (une connexion, ou des profils qui partagent la même clé), la
liste des modèles est lue une seule fois. Sauf `--no-probe`, chaque modèle configuré
est ensuite testé pour ses capacités ; le coût est annoncé et confirmé avant tout
envoi (`--yes` l'accepte d'avance ; sur un serveur local, rien n'est demandé). Le
bilan montre ensuite :

- l'état de chaque profil : modèle listé, arrêt annoncé, retiré ou absent de la
  liste, et le résultat des tests ;
- les **mises à jour proposées** : fenêtre de contexte et sortie maximale publiées
  dans la liste (jamais une fenêtre maximale, comme celle d'Ollama : la fenêtre
  d'un serveur local dépend de sa mémoire) ; requêtes et tokens par minute lus dans les en-têtes d'une réponse
  (Anthropic, OpenAI) ; quota par jour ou par minute cité par un refus 429 (Gemini).
  Les limites sans fenêtre documentée (compatibles OpenAI) ne sont jamais reportées ;
- les **valeurs choisies à la main**, conservées, avec la commande qui adopterait
  la valeur du fournisseur ;
- les **modèles à envisager** : seulement ceux qui sont meilleurs sur un critère
  publié par le fournisseur (fenêtre ou sortie plus grande, publication plus
  récente, gratuité), ou qui remplaceraient un modèle disparu, retiré ou dont
  l'arrêt est annoncé. Rien n'est créé : le bilan donne les commandes `providers
  test` et `providers add` pour essayer puis adopter un modèle.

Un réglage n'est mis à jour que s'il est vide, ou s'il vaut encore ce qu'un
rafraîchissement précédent y a écrit : Nemo note ces valeurs dans le profil
(`discovered`). Une valeur que tu as changée depuis, ou posée avant tout
rafraîchissement (par `providers add`, `set-model-limits`, `set-runtime` ou un
script), n'est jamais remplacée. Une valeur saisie par `providers add --max-*`,
`set-model-limits`, `set-context-limit` (y compris `--clear`) ou `set-runtime`
appartient à l'utilisateur même si elle égale celle du rafraîchissement.

Quand aucun profil n'a pu être interrogé (serveur injoignable, clé absente,
trousseau inaccessible), le bilan porte le badge « aucun profil interrogé » au
lieu de « à jour », le statut JSON est `incomplete` et la commande sort avec le
code 2. Si une partie seulement a pu être lue, le badge est « lecture incomplète »,
le statut JSON aussi, et le code reste 0.

Les mises à jour s'appliquent après confirmation, ou avec `--yes`. Un profil dont le
modèle a disparu (absent ou retiré de la liste, et aucun test ne prouve le
contraire) n'est jamais retiré par `--yes` seul. La disparition est **confirmée**
quand la liste déclare le modèle retiré, ou quand un test le dit introuvable ;
sinon le modèle manque seulement à la liste : il peut être caché à cette clé ou
renommé.

- Dans un terminal, chaque profil a sa propre question (non par défaut), qui dit
  ce qui confirme la disparition, ou donne la commande `providers models
  --profile <p> --search <modèle>` pour vérifier, et nomme les défauts et chaînes
  de secours que le profil quitterait.
- `--remove-missing` retire sans question les profils dont la disparition est
  confirmée. Les autres sont demandés dans un terminal ; sans terminal, ils sont
  gardés et signalés avec la commande qui les retire (`providers remove <p>`).
  Avec `--no-probe`, seule une liste qui déclare le modèle retiré confirme.

Seul le test d'une capacité que le profil déclare peut confirmer une disparition,
et seulement par un 404 qui vise le modèle : modèle placé dans l'adresse (Gemini),
route qui existe toujours (génération Anthropic et Ollama) ou refus qui le nomme
(`model_not_found`, `not_found_error`, erreur JSON d'Ollama). Un autre 404 est
rapporté « introuvable : ce service ne sert pas `/embeddings`, ou ne connaît pas ce
modèle » et ne confirme rien. Une liste incomplète ne déclare aucun modèle
disparu. Le retrait enlève aussi le profil des chaînes de secours et des défauts de
capacité qu'il occupait. Sans terminal et sans
`--yes`, la commande n'affiche que le bilan.

Le registre n'est pas verrouillé pendant les requêtes et les questions : les
changements acceptés s'écrivent à la fin, en une fois, sur le registre relu. Un
profil qu'une autre commande a changé entre-temps (modèle, adresse, connexion ou
valeur concernée ; pour un retrait, n'importe quel réglage) ou retiré est laissé
tel quel et signalé, avec la commande qui le rafraîchit à nouveau (`skipped` en
JSON).

### Format de `ai/providers.toml`

Le fichier porte sa propre version (`schema_version = 1`) et contient le
registre des profils dans la table `providers`. Le registre porte la version
minimale qui décrit son contenu : v4 sans connexion, valeur rafraîchie ni fenêtre Ollama confirmée, v5 dès
qu'une connexion existe ou qu'un profil note des valeurs écrites par
`providers refresh` (table `discovered`) ou une fenêtre confirmée
(`large_context_confirmed`). Un Nemo antérieur continue donc de lire
un registre v4, et refuse un registre v5 au lieu d'ignorer la clé partagée de ses
profils. Les registres v1 à v3 sont migrés en mémoire à la lecture et réécrits à
la première modification : un diagnostic, une liste ou une aide ne touchent pas
le fichier. Les
commandes `nemo config providers …` écrivent ce fichier ; une édition manuelle
doit respecter cette structure :

```toml
schema_version = 1

[providers]
schema_version = 4

[providers.default_providers]
text_generation = "gemini-main"

[[providers.providers]]
id = "gemini-main"
kind = "gemini"
model = "gemini-model"
capabilities = ["text_generation"]
max_context_tokens = 1048576
max_supported_output_tokens = 65536

[providers.providers.retry_policy]
max_attempts = 3
base_delay_ms = 500
max_delay_ms = 8000
max_retry_after_seconds = 60
jitter_percent = 20
```

Avec une connexion, le registre passe en v5 ; le profil rattaché recopie
l'adresse et la variable d'identifiant de sa connexion, et le registre refuse
toute divergence entre les deux :

```toml
[providers]
schema_version = 5

[[providers.providers]]
id = "gemini-main"
kind = "gemini"
model = "gemini-model"
connection = "google"
capabilities = ["text_generation"]

[[providers.connections]]
id = "google"
kind = "gemini"
```

Après `providers refresh`, un profil note les valeurs que le rafraîchissement y a
écrites. Ne modifie pas cette table à la main : changer la valeur du profil
lui-même suffit à la protéger des rafraîchissements suivants.

```toml
[[providers.providers]]
id = "gemini-main"
kind = "gemini"
model = "gemini-model"
max_context_tokens = 1048576
max_supported_output_tokens = 65536

[providers.providers.discovered]
max_context_tokens = 1048576
max_supported_output_tokens = 65536
refreshed_at = "2026-12-20T10:00:00Z"
```

Les valeurs de capacité ci-dessus sont des exemples : elles doivent provenir de
la documentation du modèle réellement configuré.

Avant toute modification qui retire un profil ou une connexion (`providers
remove`, `connections remove`, retrait par `providers refresh`), Nemo copie le
fichier tel qu'il était dans `ai/backups/providers-<date UTC>.toml` (fichier
0600, dossier 0700) et donne le chemin de la copie. Sans copie possible, rien
n'est retiré. Seules les copies les plus récentes sont gardées
(`ai.registry.backups_kept` dans `config/defaults.json`, 5 par défaut, de 1 à 50).
Le registre ne contient aucun secret : pour revenir en arrière, remplace
`ai/providers.toml` par une copie, sans commande Nemo en cours. Les clés d'un
profil retiré restent dans le trousseau tant que rien ne les retire
explicitement.

## Retries, fallbacks et erreurs

Les erreurs HTTP sont classées sans exposer le corps fournisseur : `503/502/504/529` signifie une indisponibilité temporaire, `429` un quota ou une limite de débit, `401/403` un problème d'identification ou d'autorisation, et `404` un modèle ou endpoint inexistant.

**Retry (même profil).** Les timeouts, erreurs de transport et HTTP 408/425/429/500/502/503/504/529 sont réessayés selon la politique `retry_policy` du profil. Les profils sans cette section reçoivent les valeurs de `config/defaults.json` (`ai.retry`) : trois tentatives au total, délai exponentiel de 500 ms plafonné à 8 s, jitter de 20 % et prise en charge de `Retry-After` jusqu'à 60 s. Les délais `Retry-After` numériques et HTTP-date sont reconnus. Si le serveur demande un délai supérieur au maximum configuré, Nemo ne réessaie pas trop tôt : l'erreur remonte au routeur et le profil passe en cooldown. Les erreurs 400/401/403/404, les requêtes invalides, les réponses JSON invalides et les preuves métier invalides ne sont jamais réessayées sur le même profil.

**Fallback (profil suivant).** Un profil peut référencer une liste ordonnée de profils alternatifs. Après épuisement des retries du profil courant, la bascule est déclenchée pour : timeout, transport, HTTP 401/403/408/425/429/500/502/503/504/529, cooldown actif, quota local atteint ou attente de quota trop longue, et identifiant absent. Les erreurs HTTP 400 et 404, les requêtes invalides, les réponses JSON invalides, les preuves invalides et un blocage explicite du modèle (`model_outcome_blocked`) ne déclenchent pas de bascule.

Chaque route conserve son propre modèle, son endpoint, sa politique de retry et son identifiant de profil. Les prompts sont réutilisés, mais le champ `model` de la requête est remplacé par le modèle de la route appelée. Le profil qui a réellement répondu est enregistré dans chaque checkpoint, dans le rapport d'opération et dans l'usage ; les secrets et corps d'erreur ne sont jamais ajoutés aux journaux de fallback.

Pour que la planification reste sûre, **tous les profils d'une chaîne fallback doivent déclarer `max_context_tokens` et `max_supported_output_tokens`** et calculer des budgets compatibles avec ceux de la route principale pour One-Shot, Map et Reduce. Ces limites se déclarent à la main ou se complètent, à la demande, avec ce que le fournisseur publie (`providers refresh`) ; Nemo ne les devine jamais.

```bash
nemo config providers add openai-main --kind openai --model gpt-model
nemo config providers add gemini-backup --kind gemini --model gemini-model
nemo config providers add ollama-local --kind ollama --model qwen-local
nemo config providers set-model-limits openai-main --max-context-tokens 128000 --max-output-capacity-tokens 4096
nemo config providers set-model-limits gemini-backup --max-context-tokens 32768 --max-output-capacity-tokens 4096
nemo config providers set-model-limits ollama-local --max-context-tokens 16384 --max-output-capacity-tokens 4096
nemo config providers set-fallbacks openai-main --fallback gemini-backup --fallback ollama-local
nemo config providers defaults set text_generation openai-main
```

Sans option `--fallback`, `set-fallbacks` efface la chaîne. Une référence absente, un cycle, un doublon, une capacité non déclarée ou des budgets fallback insuffisants invalident la modification. Les identifiants des profils secondaires sont résolus indépendamment ; un profil sans identifiant est ignoré et n'empêche pas le profil suivant d'être essayé.

## Contrat de sortie structurée

- Chaque génération structurée utilise une enveloppe Nemo Outcome v1 : `outcome: "success"` contient le payload métier dans `result` et `issue: null`; `outcome: "blocked"` impose `result: null` et un diagnostic typé dans `issue`.
- Le modèle doit faire de son mieux par défaut. Les incertitudes ou contradictions localisées restent dans un résultat prudent; `blocked` est réservé aux entrées essentielles si incohérentes, inutilisables ou incomplètes qu'un résultat serait trompeur ou contre-productif.
- Une issue bloquante cite uniquement des identifiants fournis à l'opération et propose de 1 à 5 actions concrètes. Nemo l'expose sous le code `model_outcome_blocked`; elle n'entraîne ni retry, ni fallback, ni escalade du budget de sortie.
- Un blocage Map arrête le résultat final sans invalider les checkpoints déjà validés ; l'utilisateur peut corriger la séance puis relancer, et seules les unités non validées sont rejouées.
- Les réponses brutes, l'alias de modèle demandé et les compteurs de tokens disponibles sont conservés par tentative pour audit (`<vault>/operations/<call-id>/attempt-N/`).
- Le contenu généré reste un brouillon : aucun adaptateur ne l'approuve, et la validation locale ne remplace pas la revue humaine.
- Le streaming n'est pas implémenté ; les capacités l'indiquent explicitement.
- Pour Gemini `generateContent`, la clé est envoyée dans l'en-tête `x-goog-api-key`, jamais dans l'URL.

## Contrat de modèle, comptage et marges d'utilisation

Chaque `ProviderProfile` décrit le contrat technique utilisé par le moteur de budget. Il sépare les capacités déclarées du modèle, les caractéristiques du tokenizer, les surcoûts de format de requête et les plafonds d'utilisation. Ces champs sont propres au profil : deux profils qui ciblent le même fournisseur peuvent déclarer des contextes, tokenizers, endpoints ou politiques différents. Nemo ne déduit aucune capacité du type de fournisseur, du nom commercial ou d'une table de modèles : un profil sans `max_context_tokens` et `max_supported_output_tokens` reste affichable et éditable, mais ne peut lancer aucune génération.

Capacités déclarées :

- `max_context_tokens` : fenêtre de contexte annoncée pour le modèle.
- `max_input_tokens` : plafond d'entrée indépendant lorsqu'il diffère de la fenêtre globale ; s'il est absent, la limite de contexte sert de plafond d'entrée.
- `max_supported_output_tokens` : capacité maximale de sortie, distincte du budget demandé pour une requête.
- `model_contract.context_accounting` : `shared_window` lorsque l'entrée et la sortie partagent la fenêtre, ou `separate_input_output` lorsqu'elles sont déclarées séparément.

Les pourcentages `context_utilization_percent` et `output_utilization_percent` définissent la marge opérationnelle du profil ; ils sont appliqués avant les ratios One-Shot/Map/Reduce. `max_estimation_error_percent` définit la tolérance acceptée pour les comptages approximatifs. Les budgets restent calculés et ne sont pas enregistrés comme des capacités du modèle.

Le sous-objet `model_contract.tokenizer` décrit le backend : `provider_estimate`, `tiktoken`, `hugging_face`, `sentence_piece` ou `provider_reported`. Nemo charge localement les encodages tiktoken disponibles et les fichiers Hugging Face/SentencePiece configurés. Les fichiers locaux doivent déclarer une empreinte SHA-256 ; elle est vérifiée avant le comptage et le tokenizer est mis en cache en mémoire. Un chemin `tokenizer_file` relatif est résolu depuis le répertoire du fichier qui le déclare (`ai/` pour la configuration courante ; racine du répertoire de configuration pour un ancien `providers.toml` migré). `provider_reported` n'est pas utilisable comme compteur pré-appel ; un repli vers l'estimateur du profil doit être explicitement autorisé. Aucun backend Gemini local exact n'est déclaré sans validation différentielle.

Le sous-objet `model_contract.request_accounting` déclare les coûts fixes, par message et par outil. Le comptage canonique inclut les instructions système, le prompt rendu, le schéma et l'overhead déclaré ; les sous-comptages source/métadonnées servent au diagnostic et ne sont pas additionnés deux fois.

Les defaults génériques sont centralisés dans `config/defaults.json`, sous `ai.model_contract`, `ai.tokenizer`, `ai.request_accounting`, `ai.output_estimation` et `ai.token_budget` (un fichier historique qui ne déclare que le bloc `llm` est normalisé au chargement). Les profils sans ces champs restent lisibles ; leurs valeurs effectives proviennent de ces defaults, puis sont persistées lors de leur prochaine modification.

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

# Avec --tokenizer-file (relatif au dossier `ai/` de la configuration de Nemo) et --sha256, le
# fichier doit exister et porter cette empreinte : sinon l'enregistrement est refusé.

# Surcoûts de requête
nemo config providers set-request-accounting <profile-id> \
  --fixed-overhead-tokens <tokens> \
  --per-message-overhead-tokens <tokens> \
  --per-tool-overhead-tokens <tokens>

# Ratios One-Shot / Map / Reduce, communs à toutes les opérations IA
nemo config providers set-budget-ratios <profile-id> \
  --single-shot-output-compression-divisor <ratio> \
  --map-input-context-divisor <ratio> \
  --reduce-input-context-divisor <ratio> \
  --reduce-output-capacity-divisor <ratio>

# Contrôle
nemo config providers inspect <profile-id>
nemo config providers list
```

`set-pricing <profile-id> --currency EUR --input-per-million 0,15 --output-per-million 0,6` déclare le tarif du modèle (Nemo n'en connaît aucun) : `nemo ai usage` calcule alors le coût de chaque appel, avec le nom du barème (`--pricing-version`, par défaut le mois courant). La virgule et le point décimal sont acceptés ; `--clear` retire le tarif. Un changement d'adresse ou de modèle remet le tarif à zéro (`providers refresh` ne le relit pas : il faut le redéclarer). Le bloc enregistré est `[providers.providers.pricing]` dans `ai/providers.toml`.

Les paramètres absents d'une commande restent inchangés. `set-model-limits` préserve les ratios, le runtime et les réglages de retry, et enregistre les ratios par défaut dans les profils historiques qui en étaient dépourvus ; `set-budget-ratios` n'est nécessaire que pour les personnaliser. `set-context-limit <profile-id> --tokens <n>` modifie la fenêtre de contexte déclarée ; `--clear` l'efface explicitement. Une capacité de sortie ou une entrée maximale supérieure à la nouvelle fenêtre est ramenée à cette fenêtre ; avec `--json`, le champ `lowered` liste les capacités ramenées. Pour un profil Ollama, une fenêtre au-delà de la plus grande taille de `ai.ollama.context_window_presets` (32 768 par défaut) se confirme : Ollama en réserve toute la mémoire au chargement du modèle. La commande le demande, ou l'accepte avec `--yes`, et note la fenêtre confirmée dans le profil (`large_context_confirmed`, registre v5) ; `nemo doctor` avertit tant qu'une telle fenêtre n'est pas confirmée.

En mode humain, `providers list` présente les capacités, les budgets sûrs et les budgets One-Shot/Map/Reduce calculés (entrée/sortie), le fan-in Reduce, puis le tokenizer, les quotas runtime et les fallbacks. Les valeurs RPM/TPM indiquent uniquement les limites locales configurées dans Nemo ; « non configuré » ne signifie pas que le fournisseur n'impose aucun quota. `providers inspect <id>` affiche le même résumé pour un profil, suivi de sa configuration détaillée. Les deux commandes conservent une structure destinée aux scripts avec `--json`.

### Ratios de budget

Les ratios sont enregistrés dans chaque profil sous `token_budget_ratios` (l'ancien nom `digest_budget_ratios` reste lisible). Ce sont des proportions, jamais des budgets absolus : le même algorithme sert à tous les types de profils. Les pourcentages de `model_contract` et les diviseurs du profil forment deux plafonds indépendants ; pour chaque étape, le budget actif retient le plus prudent. Les diviseurs fixent aussi la réserve technique de contexte et le fan-in Reduce initial. `tokens_per_byte_numerator` / `tokens_per_byte_denominator` alimentent l'estimateur prudent du profil (et la réservation TPM) ; ce n'est pas un tokenizer exact. `reduce_fan_in_multiplier` (ancien nom : `reduce_output_group_balance_divisor`, encore lu) multiplie le fan-in Reduce théorique. Les anciens réglages `map_overlap_divisor`, `token_budget_ratios.output_escalation_multiplier`, `map_overlap_percent` et `multimodal_accounting` ont été retirés car aucun calcul ne les lisait ; ils sont ignorés à la lecture et effacés du registre.

Valeurs livrées (`ai.token_budget`), écrites dans le profil à sa première sauvegarde :

```toml
[providers.providers.token_budget_ratios]
context_overhead_divisor = 256
single_shot_input_context_divisor = 8
single_shot_output_capacity_divisor = 2
single_shot_output_compression_divisor = 4
map_input_context_divisor = 32
map_output_capacity_divisor = 16
reduce_input_context_divisor = 4
reduce_output_capacity_divisor = 4
reduce_fan_in_multiplier = 2
reduce_fan_in_divisor = 2
tokens_per_byte_numerator = 1
tokens_per_byte_denominator = 3
```

À titre d'illustration, un profil déclarant 1 048 576 tokens de contexte, 65 536 tokens de sortie et une fenêtre partagée, avec ces ratios et les marges livrées, donne : réserve de contexte 4 096 ; One-Shot 110 899 en entrée / 27 852 en sortie ; Map 27 724 / 3 481 ; Reduce 221 798 / 13 926 ; fan-in Reduce 8. Ces résultats sont recalculés depuis chaque profil, pas stockés comme constantes. Le calcul est détaillé dans [Moteur IA `nemo-ai`](./nemo-ai-engine.md#budgets-par-étape).

En cas de sortie tronquée (`MAX_TOKENS`), le moteur augmente le budget de sortie selon `model_contract.output_estimation.output_escalation_multiplier` (réglable avec `set-budget-ratios --output-escalation-multiplier`), sans dépasser la capacité déclarée ; chaque tentative est persistée séparément. Si un groupe Reduce reste tronqué au plafond, le moteur réduit le fan-in selon `reduce_group_shrink_percent` et replanifie le niveau ; une paire encore tronquée fait échouer l'opération explicitement.

Le default historique `digest.max_output_tokens` n'est plus utilisé : supprime-le avec `nemo config defaults reset digest.max_output_tokens` et déclare les capacités par profil avec `set-model-limits`.

## Limites runtime RPM/TPM, concurrence et cooldown

Les profils peuvent déclarer des limites explicites dans leur configuration `runtime`. Nemo ne déduit jamais les quotas commerciaux d'un fournisseur : les valeurs RPM/TPM et journalières restent absentes tant que l'utilisateur ne les configure pas ; la concurrence maximale vaut 1 par défaut.

```bash
nemo config providers set-runtime openai-main \
  --rpm 60 --tpm 90000 --concurrency 2 \
  --cooldown-base-seconds 30 --cooldown-max-seconds 300

# Quota journalier de requêtes (RPD) et moment où le fournisseur le remet à zéro :
# heure locale (HH:MM, défaut 00:00) dans le fuseau du fournisseur.
nemo config providers set-runtime gemini-main --rpd 20 \
  --daily-reset-timezone America/Los_Angeles --daily-reset-time 00:00
nemo config providers set-runtime autre-profil --rpd 200 \
  --daily-reset-timezone UTC --daily-reset-time 07:00

# Retirer le RPD, ou revenir à la fenêtre glissante de 24 h
nemo config providers set-runtime gemini-main --clear-rpd
nemo config providers set-runtime gemini-main --clear-daily-reset

# Retirer un quota sans modifier les autres paramètres
nemo config providers set-runtime openai-main --clear-rpm
```

Déclare le RPD quand le fournisseur en impose un (par exemple les paliers gratuits de
Gemini) : sinon Nemo ne le découvre qu'au premier 429, quand le quota est déjà épuisé.

La limite journalière de jetons (`max_tokens_per_day`), l'attente maximale sur quota (`max_quota_wait_seconds`, 900 s livré) et le partage de quotas entre profils (`quota_group`, limites identiques exigées) se déclarent dans la table `runtime` du profil dans `ai/providers.toml` ; `set-runtime` ne les expose pas.

RPM et TPM utilisent une fenêtre glissante de 60 secondes. Les limites journalières (requêtes et tokens) valent pour tous les fournisseurs, et la remise à zéro se configure profil par profil :

- **`daily_reset_timezone`** (fuseau IANA du fournisseur) et **`daily_reset_time`** (heure locale `HH:MM` dans ce fuseau, `00:00` par défaut) : le compteur repart de zéro à chaque remise à zéro, comme chez le fournisseur. Les requêtes déjà faites depuis la dernière remise à zéro sont comptées, les précédentes ignorées : Nemo recalcule à chaque requête, sans action de ta part.
- **Sans fuseau** : fenêtre glissante de 24 h. C'est plus prudent, mais un modèle peut rester bloqué plusieurs heures après la remise à zéro réelle.

Les compteurs sont communs à tous tes vaults (`<data>/ai/runtime.sqlite3`) et les instants sont calculés en UTC : aucun vault n'intervient. L'heure de reprise annoncée lors d'une longue attente de quota s'affiche à l'heure de la machine. La réservation TPM compte les prompts système/utilisateur, le schéma JSON et la sortie maximale, avec le ratio de tokenisation du profil actif ; elle n'est jamais diminuée lorsque le fournisseur rapporte un usage réel plus élevé. Chaque tentative HTTP consomme une entrée RPM/TPM. Quand un quota local est atteint, la commande attend (événement `quota_wait`) dans la limite de `max_quota_wait_seconds`, sinon bascule vers le fallback.

Après épuisement des retries, une défaillance de transport ou un statut HTTP admissible active un cooldown exponentiel borné par la configuration ; les erreurs 401/403 n'en déclenchent pas. Un `Retry-After` reconnu est respecté jusqu'à 24 heures. Réservations, concurrence et cooldowns sont persistés dans `<données utilisateur>/ai/runtime.sqlite3` : ils sont partagés entre processus Nemo et entre vaults, et survivent à un redémarrage.

### Nouvelles tentatives et cooldowns : régler et inspecter

Un cooldown est une pause du profil, pas un quota. Il commence quand toutes les tentatives d'une requête ont échoué sur une erreur transitoire : délai dépassé, transport, HTTP 408/425/429/500/502/503/504/529. Il dure `cooldown_base_seconds`, puis double à chaque nouvel échec consécutif jusqu'à `cooldown_max_seconds`, et le premier succès l'efface. Un HTTP 503 signifie que le serveur du fournisseur est surchargé : ton quota peut être intact alors que le modèle refuse les requêtes.

Pendant un cooldown :

- **profil choisi** (`--provider` ou profil par défaut) : Nemo attend si la pause restante ne dépasse pas une minute, sinon il passe au profil de secours ;
- **profil de secours intermédiaire** : il est sauté sans requête HTTP ;
- **dernier profil de la chaîne** : Nemo attend la fin de la pause.

La bascule nomme le profil écarté, la cause et la fin de la pause, par exemple : « Bascule vers le profil de secours `gemini-3-1-flash-lite` : `gemini-3-5-flash-lite` indisponible (HTTP 503, serveur du fournisseur surchargé), écarté jusqu'à 11:22:46 (encore 30 s) ».

```bash
# Voir les pauses actives (communes à tous les vaults ; aucun vault requis)
nemo ai cooldowns

# Lever la pause d'un profil (et de son quota_group), ou de tous ; RPM/TPM/RPD restent comptés
nemo ai cooldowns clear gemini-main
nemo ai cooldowns clear --all

# Espacer les nouvelles tentatives d'un profil : 4 appels, 3 s puis 6 s puis 12 s
nemo config providers set-retry gemini-main \
  --max-attempts 4 --base-delay-ms 3000 --max-delay-ms 20000

# Revenir à la politique livrée, éventuellement en gardant un réglage
nemo config providers set-retry gemini-main --reset
nemo config providers set-retry gemini-main --reset --max-attempts 5
```

`set-retry` accepte aussi `--max-retry-after-seconds` (le plus long `Retry-After` qu'on accepte d'attendre sur le même profil) et `--jitter-percent` (0 à 50). Contre une surcharge passagère (503), des tentatives espacées de quelques secondes réussissent plus souvent que la politique livrée (500 ms, puis 1 s). Chaque tentative consomme une requête de ton quota RPM et RPD : avec un petit RPD, garde `--max-attempts` bas.

## Choisir un modèle confortable : fenêtres et quotas recommandés

Ces repères viennent d'un essai réel : `digest run --detail-level detailed --enrich`
sur une séance dont le paquet source fait environ 50 000 jetons (10 unités Map), avec
des modèles Gemini. Les valeurs sont des ordres de grandeur, pas des garanties. Les
niveaux `standard` et `concise` produisent des sorties plus courtes ; ils n'ont pas
encore été mesurés.

**Ce que l'essai a mesuré**

| Étape | Unités | Entrée max | Sortie max |
|---|---|---|---|
| Map | 10 | ~7 400 jetons | ~9 400 jetons, plus jusqu'à ~4 800 de raisonnement |
| Reduce | 5 sur 3 niveaux | ~47 000 jetons | ~34 000 jetons |
| Questions sources | 12 | ~6 100 jetons | ~7 900 jetons |
| Enrichissement | 5 | ~3 500 jetons | ~1 100 jetons |

Une Reduce détaillée compresse peu : elle rend souvent 70 à 90 % de ce qu'elle reçoit.
La dernière Reduce est donc la plus grosse requête du digest.

**Recommandations pour un digest détaillé**

| Réglage | Minimum utilisable | Confortable | Pourquoi |
|---|---|---|---|
| Fenêtre de contexte (`max_context_tokens`) | 128 000 | 200 000 et plus | la dernière Reduce dépasse 47 000 jetons en entrée et peut réserver plus de 50 000 jetons en sortie |
| Sortie max du modèle (`max_supported_output_tokens`) | 32 000 | 64 000 | la dernière Reduce a produit ~34 000 jetons ; en dessous, elle est tronquée |
| TPM | 120 000 | 250 000 | Nemo réserve l'entrée plus la sortie maximale : la plus grosse requête approche 100 000 jetons |
| RPM | 5 | 10 et plus | avec 5, Nemo attend entre deux requêtes ; ça ralentit sans bloquer |
| Requêtes par jour, pour **un** digest | ~40 | 100 et plus | ~35 requêtes utiles (unités, escalades de sortie, questions, enrichissement), plus les reprises sur 429 ou 503 |

Conséquences pratiques :

- Un modèle limité à 20 requêtes par jour ne suffit pas pour un digest détaillé et enrichi
  à lui seul. Déclare une **chaîne de secours**
  (`nemo config providers set-fallbacks`), si possible terminée par un modèle à quota
  journalier élevé, et déclare le RPD et l'heure de remise à zéro de chaque profil (voir
  la section précédente). Nemo passe au profil suivant dès qu'un quota est atteint.
- Un modèle à petite fenêtre (par exemple 12 000 jetons d'entrée, 4 000 de sortie et
  15 000 TPM) ne convient pas au digest détaillé : la Reduce n'y tient pas. Il reste
  utilisable pour des opérations courtes.
- Les modèles qui raisonnent avant de répondre consomment une partie de la sortie avec
  leur raisonnement. Nemo apprend leur consommation réelle et ajuste la réservation ;
  prévois quand même une sortie maximale large.
- `nemo digest plan` affiche le découpage prévu, sans aucun appel ;
  `nemo ai usage --operation <id>` montre ensuite la consommation réelle.

## Exécution d'un digest

Prépare d'abord les sources, puis lance une génération avec le profil sélectionné :

```bash
nemo digest prepare <session-ref>
nemo digest run <session-ref>
# sélectionner explicitement un profil et un paquet préparé
nemo digest run <session-ref> --provider claude --packet <packet-ref>
# choisir un profil local déjà déclaré et doté de ses propres capacités
nemo digest run <session-ref> --provider local
```

Le dernier paquet préparé pour la séance est sélectionné par défaut ; `--packet` cible un paquet immuable précis. La génération est une opération `digest` du moteur `nemo-ai` : choix One-Shot ou Map-Reduce, subdivision aux frontières sémantiques, quotas, retries, fallbacks et checkpoints sous `<vault>/ai/checkpoints/<operation-id>/`. Chaque unité Map produit un fragment dont les citations sont vérifiées contre le texte réellement transmis ; le modèle cite les identifiants d'extraits fournis et Nemo les résout vers la ressource et ses coordonnées de page ou de temps canoniques (le modèle ne génère pas lui-même les timestamps d'une preuve audio). Reduce consolide les fragments sans pouvoir ajouter de preuve ni de topic absents de ses enfants.

Chaque nouvelle génération crée un job `digest`, une tentative et un dossier immuable `.nemo/digests/runs/<session-id>/run-<run-id>/` contenant :

| Fichier | Contenu |
|---|---|
| `request.json` | référence de l'opération nemo-ai (`ai_operation_id`, type, version sémantique, empreinte des entrées, mode) ; aucun prompt ni secret |
| `raw-response.json` | résultat JSON renvoyé par le moteur |
| `digest.json` | digest validé localement, `needs_review` |
| `manifest.json` | profil et modèle, mode, unités Map et niveaux Reduce, étapes réutilisées, usage, profils réellement utilisés, enrichissement |
| `user-instructions.txt` | snapshot de la consigne ponctuelle, s'il y en a une |
| `source-questions/manifest.json` | extraction des questions présentes dans les sources |
| `enrichment/validated.json` | compléments pédagogiques, seulement avec `--enrich` |

Les preuves sur PDF doivent référencer une page existante, celles d'une transcription approuvée un intervalle réellement couvert, et celles d'un texte non paginé un extrait exact de la ressource. Un résultat invalide est conservé avec un manifeste d'échec et le job passe à l'état `failed`. Le digest n'est jamais adopté automatiquement.

Relancer `nemo digest run` sur des entrées identiques réutilise le run terminé sans appel IA, ou reprend un run incomplet ; `--recompute`, `--abandon` et `--resume <run-ref>` permettent de décider autrement. `nemo digest resume <run-ref>` rejoue seulement les étapes non validées, avec le profil et le modèle d'origine. Ces règles, le diagnostic (`digest plan`, `estimate`, `runs`, `usage`) et la progression sont décrits dans [Budgets adaptatifs des digests](./digest-adaptive-budget.md).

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

Pour parcourir tous les éléments d'un digest avec un récapitulatif avant application, utilise plutôt `nemo iter start digest --run <run-ref>` (voir [Revue humaine interactive](./review-iterations.md)).

Chaque action produit `reviews/revision-NNNNNN.json` dans le dossier du run. Une action écrit un petit enregistrement (`digest_review_delta`) qui ne contient que les éléments qu'elle a modifiés ; la première révision, puis une révision sur 50, est un instantané complet (`digest_review_snapshot`). Chaque enregistrement porte l'empreinte du digest source et celle de l'enregistrement précédent. La relecture part du dernier instantané complet et applique les enregistrements suivants : elle ne dépend pas de la taille de l'historique, et les runs écrits avant ce format (un instantané complet par action) restent lisibles. Les chemins et identifiants d'éléments sont contrôlés à la relecture. L'artefact IA `digest.json` n'est jamais modifié.

L'adoption produit `academic-years/<année>/courses/<cours>/sessions/<séance>/notes/digest-<run>-r<revision>.md`. Le fichier ne contient que les éléments `approved`, leurs références et métadonnées de séance. Une répétition de la même adoption vérifie le contenu existant et réindexe la même note ; un contenu différent au même chemin est refusé, jamais écrasé. Une nouvelle décision de revue crée une nouvelle révision et donc une nouvelle note versionnée.

La comparaison des runs est disponible avec `nemo runs diff <run-ref>` (ou `--against <run-ref>` pour une base explicite). Elle compare le run choisi au précédent run réussi de la même séance, rapproche les éléments par ID exact et mesure l'évolution des sources citées et des preuves. Elle est en lecture seule ; les différences d'ID ne sont pas rapprochées par similarité textuelle.
