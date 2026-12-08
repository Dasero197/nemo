# Référence complète de la CLI Nemo

> Référence statique générée à partir des sorties Clap (`nemo <commande> --help`). Les commandes, arguments, options, valeurs possibles et defaults proviennent du binaire construit dans ce dépôt. Certains defaults affichés par Clap sont lus dans `config/defaults.json` par le crate `nemo-config` au démarrage. Pour une version installée différente, `nemo --help` et `nemo <commande> --help` sont la source de vérité. La configuration centrale et ses priorités sont décrites dans [defaults-configuration.md](./defaults-configuration.md).

## Options globales

- `--vault <VAULT>` (ou `NEMO_VAULT`) sélectionne le vault.
- `--json` écrit une enveloppe `PresentationModel` sur `stdout` (`title`, `badge`, `sections` et, lorsqu'elle existe, `data`). Les événements de progression des commandes longues restent sur `stderr`.
- Toutes les sorties Nemo, y compris l'aide Clap, les diagnostics textuels, les tableaux, les prompts et les résumés d'opérations, passent par `nemo-cli::cli::output` et les renderers `PrettyRenderer`/`JsonRenderer` de `nemo-core`. Aucun format JSON historique n'est maintenu : le contrat structuré unique est volontairement breaking pendant le développement.
- `nemo ingest record` est une commande interactive réservée à un TTY ; ses panneaux, états, prompts et progression utilisent le même renderer. Le mode JSON est refusé pour cette capture non bornée.
- Les serveurs temporaires de quiz web et d’import mobile retournent leurs informations de démarrage à la CLI ; ils n’écrivent jamais directement dans le terminal. L’adaptateur CLI les présente avec le renderer commun.
- `--quiet` demande au renderer de masquer les progressions et notifications routinières ; les débuts/fins de tâche, résultats, interactions, avertissements et erreurs restent visibles.
- Par défaut, WARN/ERROR sont enregistrés dans `.nemo/logs/nemo-AAAA-MM-JJ.log` (rotation quotidienne, segments de 10 Mio et conservation de 14 jours). Les événements techniques ne sont jamais imprimés directement dans le terminal.
- `--info` active l’enregistrement des événements techniques INFO et supérieurs dans les fichiers journaux.
- `--debug` active l’enregistrement des événements techniques DEBUG et supérieurs dans les fichiers journaux.
- `--info` et `--debug` n’affectent pas l’interface et restent applicables avec `--quiet` ou `--json`.
- Sans option de verbosité explicite, `RUST_LOG` fournit le filtre avancé du fichier ; `--info` et `--debug` ont priorité sur cette variable. `NEMO_LOG_DIR` permet de choisir explicitement le dossier des journaux.
- `--no-interactive` refuse toute question interactive.
- `--yes` confirme les opérations qui affichent un aperçu et demandent normalement un accord.
- La vérification périodique des releases se configure avec `nemo config defaults set update.check false|true`. `nemo upgrade` (alias `nemo update`) ignore ce réglage et le cache, vérifie en ligne puis lance l'installateur officiel à jour.
- `-h/--help` affiche l’aide ; `-V/--version` affiche la version.

## Découverte et contexte

- `nemo discover [--json] [--command <commande>]` expose récursivement les commandes réelles, leurs arguments, descriptions et sous-commandes.
- `nemo context set --year <année> [--course <cours>] [--session <séance>]` sélectionne plusieurs dimensions du contexte actif.
- `nemo context use <référence>` sélectionne un cours ou une séance.
- `nemo context show [--course <référence>]` affiche le contexte courant et l'état de la journée ; `nemo context clear` conserve l'historique.

## Années et audio

- `nemo year rename <référence> <nouveau-label>` renomme une année sans changer ses dépendances.
- `nemo year archive <référence>` désactive une année sans supprimer ses cours, séances ou documents.
- `nemo course show <référence>` inclut `active_session_count` dans sa vue JSON.
- `nemo course transcription-profile-set [<référence>] [--language <code>] [--prompt <texte>] [--lexicon <fichier>]` modifie uniquement les champs fournis du profil ASR ; `--clear-language`, `--clear-prompt` et `--clear-lexicon` effacent un champ sans toucher aux autres. Sans référence, Nemo utilise le cours courant ou, à défaut, le cours unique actif de l'année courante/active ; une sélection ambiguë est refusée. `nemo course transcription-profile-reset [<référence>]` applique la même résolution puis rétablit entièrement l'héritage global Nemo.
- `nemo audio list [--session <référence>] [--course <référence>] [--year <référence>]` liste les ressources audio persistées.
- `nemo audio show <audio-id> [--session <référence>] [--course <référence>] [--year <référence>]` affiche leurs métadonnées techniques et leur état inspectable.
- `nemo ingest add <fichier> [--noise-sample-seconds 5|10|15|20]` et `nemo ingest record [--noise-sample-seconds 5|10|15|20]` associent facultativement un préambule de bruit conservé dans le fichier ; en interactif, Nemo demande si le préambule est présent.
- `nemo audio normalize <ressource> --enhance minimal|speech|lecture-room [--noise-sample-seconds <secondes>] [--open]` produit une dérivation indépendante de l'original. Les alias `passthrough` et `broadcast` restent acceptés.
- `nemo audio play <ressource> [--normalized]` ouvre l'original ou la dernière dérivation normalisée.

## Opérations IA communes

- `nemo ai list` liste les opérations persistantes.
- `nemo ai show <operation-id>` affiche son état, ses tentatives et les fichiers conservés.
- `nemo ai retry <operation-id>` rejoue les étapes locales sans nouvel appel fournisseur.
- `nemo ai repair <operation-id> --file <correction.json>` applique une correction, puis revalide localement.
- `nemo digest inspect|retry|repair` fournit les variantes compatibles avec le parcours Digest.

## Transcriptions

- `nemo transcribe <ressource> [--language <code>] [--prompt <texte>] [--lexicon <fichier>] [--replace-prompt] [--replace-lexicon] [--enhance minimal|speech|lecture-room]` utilise le profil du cours propriétaire puis les options explicites de l'exécution. En mode interactif, l'audio est préparé et présenté à l'écoute avant le lancement de Whisper.
- `nemo transcript recover <job>` crée une récupération locale depuis le JSON brut d'un job Whisper échoué/interrompu, sans relancer l'inférence. Le job historique et le JSON brut restent intacts.
- `nemo transcript show <ressource>` affiche la transcription la plus récente.
- `nemo transcript edit <ressource>` prépare/ouvre un document de travail persistant ; enregistrer ou fermer un éditeur ne valide jamais. `path` affiche son chemin, `validate` approuve explicitement une nouvelle révision et `reconcile` réévalue la quarantaine sans valider le transcript principal.

## Configuration ASR

L'administration du moteur, des modèles et des profils techniques est centralisée sous `nemo config asr`. `nemo transcribe <ressource>` reste la commande d'exécution ; elle ne sert pas à administrer le catalogue.

- `nemo config asr show` affiche les préférences effectives, le modèle actif, le chemin de cache et la validité du Transcribe Set sélectionné.
- `nemo config asr engine show` affiche le moteur actif ; `nemo config asr engine set faster-whisper|whisper.cpp` change le moteur après validation de la compatibilité du Transcribe Set par défaut.
- `nemo config asr model list [--engine <engine>]` et `show <model> [--engine <engine>]` exposent le catalogue logique, le format physique, la quantification, le chemin et l'état local.
- `nemo config asr model verify <model> [--engine <engine>]` contrôle la structure requise du fichier GGML ou du répertoire CTranslate2. Tant qu'aucun manifeste n'est qualifié, cette vérification ne certifie pas la provenance ni les checksums.
- `nemo config asr model set-default <model>` met à jour l'ID logique global. Le modèle peut être sélectionné avant son installation ; le préflight de transcription signalera alors son absence.
- `nemo config asr model remove <model> [--engine <engine>]` demande une confirmation et refuse la suppression si une transcription détient le verrou d'utilisation du modèle. En non-interactif ou avec `--json`, passe `--yes` après avoir vérifié le chemin.
- `nemo config asr model download <model> [--engine <engine>]` est exposée dans l'aide et la découverte, mais refuse actuellement les artefacts sans révision immuable, taille qualifiée et SHA-256 exhaustif. Aucun téléchargement n'est tenté sur la base d'une branche ou d'une URL mutable.
- `nemo config asr transcribe-set list|show <id>` consulte les profils intégrés et personnalisés ; `clone <source> <id>` crée une copie éditable.
- `nemo config asr transcribe-set validate <id> [--engine <engine>]` vérifie le schéma et les capacités du moteur actif (ou explicitement choisi) ; `set-default <id>` refuse un profil incompatible.
- `nemo config asr transcribe-set import <fichier.toml>` importe sans écraser un profil existant ; `export <id> <fichier.toml>` exporte vers un nouveau fichier.

Les préférences `asr.*` sont persistées dans `defaults.toml`, les Transcribe Sets personnalisés dans le répertoire utilisateur `transcribe-sets/` et les modèles sous le cache `models/asr/`. La sortie `--json` et `nemo discover --command config.asr` décrivent les mêmes commandes réellement exposées par Clap.

## Comparaison des ressources

- `nemo questions compare [--course <référence>] [--limit <nombre>]` signale les doublons normalisés et similitudes.
- `nemo topics compare [--course <référence>]` signale les formulations proches dans la taxonomie.
- Ces commandes ne suppriment ni ne fusionnent automatiquement les ressources.

## Dépendances externes

Le catalogue `nemo-deps` est la source de vérité pour les contrôles et les
stratégies d'installation. `nemo doctor` vérifie les dépendances `Required` et
`Optional`, puis les prérequis `Conditional` réellement nécessaires au plan de
résolution sur la plateforme courante. Il reste en lecture seule.

- `nemo deps list` affiche les dépendances, leur statut et les stratégies
  connues pour la plateforme courante.
- `nemo deps install --needed` propose les entrées `Required` absentes et leurs
  prérequis conditionnels.
- `nemo deps install --all` inclut aussi les entrées `Optional`.
- Nemo présente les actions, les sources et les étapes manuelles avant de
  demander confirmation. `--yes` confirme explicitement le plan ; cette option
  est nécessaire lorsque le mode interactif n'est pas disponible ou est
  désactivé.
- `nemo doctor` et `nemo deps list` sont en lecture seule. Les modèles sont
  administrés sous `nemo config asr model` et non par `nemo deps install`.
  Le téléchargement `model download` reste bloqué tant que le manifeste complet
  (révision immuable, taille et SHA-256 de tous les fichiers) n'est pas qualifié ;
  `model verify` contrôle uniquement la structure locale.

### `nemo deps`

```text
Gestion des dépendances externes

Usage: nemo deps <COMMAND>

Commands:
  list     Liste les dépendances et les méthodes de résolution connues
  install  Installe les dépendances manquantes après affichage du plan
```

### `nemo deps install`

```text
Usage: nemo deps install [OPTIONS]

Options:
      --needed  Installe les dépendances requises par les fonctionnalités disponibles
      --all     Installe aussi les dépendances optionnelles
      --yes     Confirme le plan sans demander de saisie interactive
```

Les options globales `--json`, `--no-interactive`, `--vault`, `--quiet`,
`--info` et `--debug` restent disponibles selon les règles habituelles de la
CLI. En mode `--json` ou `--no-interactive`, passe `--yes` pour autoriser
l'exécution du plan.

Les blocs suivants reproduisent l’aide Clap complète de toutes les commandes et sous-commandes, y compris leurs arguments positionnels, options, valeurs de `ValueEnum`, defaults et règles de conflit/requis. Les defaults d'application sont validés avant l'analyse des arguments puis lus depuis l'instance partagée en mémoire. Les options globales peuvent apparaître à nouveau dans l’aide des sous-commandes.

`nemo config defaults show|list|set|reset` gère les préférences utilisateur persistées dans `defaults.toml`. `list` décrit les clés prises en charge, leurs types et contraintes. Ce mécanisme est distinct du fichier livré `config/defaults.json` : les valeurs applicatives ne sont pas modifiées par `set` ou `reset`. Les arguments explicites d'une commande priment sur les préférences utilisateur, elles-mêmes prioritaires sur les defaults livrés.

## `nemo`

```text
Assistant académique local-first

Usage: nemo [OPTIONS] <COMMAND>

Commands:
  setup       Configure Nemo pas à pas (vault, fuseau horaire et fournisseur IA facultatif)
  init        Initialise un nouveau vault
  upgrade     Vérifie et installe explicitement la dernière version de Nemo
  year        Gestion des années académiques
  course      Gestion des cours/matières
  session     Gestion des séances (occurrences de cours)
  context     Consulte et gère le contexte académique courant
  ingest      Import de fichiers sources dans la bibliothèque d'un cours
  doc         Gestion des ressources et de leurs associations aux séances
  audio       Inspecte et prépare les ressources audio locales
  transcribe  Transcrit une ressource audio importée avec Whisper local
  extract     Extrait le texte natif d'un PDF, avec OCR facultatif
  find        Recherche dans les notes et contenus textuels indexés
  index       Maintenance de l'index de recherche local
  digest      Prépare et génère les digests de cours
  review      Consulte, corrige, approuve ou adopte les éléments d'un digest
  runs        Compare les runs digest immuables d'une même séance
  topics      Gère la taxonomie des notions et leurs associations
  questions   Gère la banque de questions et ses versions immuables
  quiz        Démarre, reprend, consulte et exporte les quiz
  stats       Affiche les statistiques locales
  iter        Revue humaine itérative
  transcript  Consulte, récupère et corrige les transcriptions
  build       Compile un document PDF ou consulte le catalogue de construction
  pdf         Gère les thèmes PDF Typst
  jobs        Consulte et pilote les traitements enregistrés
  backup      Crée, liste et vérifie les sauvegardes
  restore     Prévalide ou restaure un snapshot
  history     Consulte et gère l'historique Git du vault
  config      Configuration utilisateur et configuration du vault
  open        Ouvre une ressource Nemo par identifiant ou un chemin historique
  doctor      Diagnostique l'environnement et, s'il existe, le vault
  deps        Vérifie et installe explicitement les dépendances externes
  today       Vue locale de la journée
  help        Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
  -V, --version         Print version
```

## `nemo upgrade`

```text
Vérifie et installe explicitement la dernière version de Nemo

Usage: nemo upgrade [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Demande au renderer de masquer les progressions et notifications ; les débuts/fins de tâche et événements importants restent visibles
      --info            Enregistre les événements techniques INFO et supérieurs dans les fichiers journaux
      --debug           Enregistre les événements techniques DEBUG et supérieurs dans les fichiers journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

La commande `upgrade` n'accepte pas `--json`, car les sorties de l'installateur
sont relayées directement. Elle télécharge le script depuis la branche `main` ;
sur Windows, le processus d'installation attend la fermeture de Nemo avant de
remplacer le binaire en cours d'utilisation.

## `nemo setup`

```text
Configure Nemo pas à pas (vault, fuseau horaire et fournisseur IA facultatif)

Usage: nemo setup [OPTIONS]

Options:
      --timezone <TIMEZONE>        Fuseau horaire IANA du nouveau vault ; les vaults existants conservent le leur
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                       Produit une sortie JSON destinée aux scripts
      --provider <PROVIDER>        Type de fournisseur IA à configurer (anthropic, gemini, openai, openai-compatible, ollama, llama-cpp)
      --model <MODEL>              Identifiant exact du modèle à utiliser
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive             Interdit les questions interactives ; les paramètres requis doivent être fournis
      --provider-id <PROVIDER_ID>  Identifiant local du profil ; défaut : `<provider>-main`
      --base-url <BASE_URL>        URL racine personnalisée ; sinon l'URL recommandée du type choisi
      --yes                        Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --api-key-env <API_KEY_ENV>  Nom de la variable d'environnement contenant la clé API, jamais la clé elle-même
      --default-provider           Sélectionne le profil configuré comme défaut pour les digests
      --skip-provider              Ignore l'étape facultative de configuration d'un fournisseur IA
  -h, --help                       Print help
```

## `nemo init`

```text
Initialise un nouveau vault

Usage: nemo init [OPTIONS]

Options:
      --timezone <TIMEZONE>  Fuseau horaire IANA (défaut : Africa/Porto-Novo)
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo year`

```text
Gestion des années académiques

Usage: nemo year [OPTIONS] <COMMAND>

Commands:
  new   Crée une année académique
  list  Liste les années académiques
  use   Active une année
  show  Affiche une année
  help  Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```
## `nemo year new`

```text
Crée une année académique

Usage: nemo year new [OPTIONS] <LABEL>

Arguments:
  <LABEL>  

Options:
      --start <START>        
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --end <END>            
      --json                 Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --timezone <TIMEZONE>  
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo year list`

```text
Liste les années académiques

Usage: nemo year list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo year use`

```text
Active une année

Usage: nemo year use [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo year show`

```text
Affiche une année

Usage: nemo year show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course`

```text
Gestion des cours/matières

Usage: nemo course [OPTIONS] <COMMAND>

Commands:
  new      Crée un cours dans l'année active ou avec --year
  list     Liste les cours
  show     Affiche un cours
  rename   Renomme un cours sans changer son identifiant
  archive  Archive un cours sans supprimer son historique
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course new`

```text
Crée un cours dans l'année active ou avec --year

Usage: nemo course new [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --year <YEAR>     
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course list`

```text
Liste les cours

Usage: nemo course list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --year <YEAR>     
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course show`

```text
Affiche un cours

Usage: nemo course show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course rename`

```text
Renomme un cours sans changer son identifiant

Usage: nemo course rename [OPTIONS] <REFERENCE> <NAME>

Arguments:
  <REFERENCE>  
  <NAME>       

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo course archive`

```text
Archive un cours sans supprimer son historique

Usage: nemo course archive [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo session`

```text
Gestion des séances (occurrences de cours)

Usage: nemo session [OPTIONS] <COMMAND>

Commands:
  new      Crée une séance pour un cours
  list     Liste les séances du cours courant ou de --course
  show     Affiche une séance
  rename   Renomme une séance
  archive  Archive une séance
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo session new`

```text
Crée une séance pour un cours

Usage: nemo session new [OPTIONS]

Options:
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --date <DATE>      
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --title <TITLE>    
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo session list`

```text
Liste les séances du cours courant ou de --course

Usage: nemo session list [OPTIONS]

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo session show`

```text
Affiche une séance

Usage: nemo session show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo session rename`

```text
Renomme une séance

Usage: nemo session rename [OPTIONS] <REFERENCE> <TITLE>

Arguments:
  <REFERENCE>  
  <TITLE>      

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo session archive`

```text
Archive une séance

Usage: nemo session archive [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo context`

```text
Consulte et gère le contexte académique courant

Usage: nemo context [OPTIONS] <COMMAND>

Commands:
  show   Affiche le contexte courant et l'état de la journée
  use    Sélectionne un cours ou une séance par référence
  set    Configure une ou plusieurs dimensions du contexte actif
  clear  Efface le contexte actif sans supprimer l'historique des sélections récentes
  help   Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo context show`

```text
Affiche le contexte courant et l'état de la journée

Usage: nemo context show [OPTIONS]

Options:
      --course <COURSE>  Filtre les informations sur un cours
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo context use`

```text
Sélectionne un cours ou une séance par référence

Usage: nemo context use [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo context set`

```text
Configure une ou plusieurs dimensions du contexte actif

Usage: nemo context set [OPTIONS]

Options:
      --year <YEAR>      Année académique à sélectionner
      --course <COURSE>  Cours à sélectionner
      --session <SESSION> Séance à sélectionner
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug            Enregistre les événements DEBUG dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo context clear`

```text
Efface le contexte actif sans supprimer l'historique des sélections récentes

Usage: nemo context clear [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo ingest`

```text
Import de fichiers sources dans la bibliothèque d'un cours

Usage: nemo ingest [OPTIONS] <COMMAND>

Commands:
  add      Importe un fichier et calcule signature, SHA-256 et taille
  record   Enregistre le microphone dans une séance avec des contrôles adaptés au terminal
  recover  Liste les captures récupérables ; l'import nécessite une sélection explicite
  discard  Supprime une capture récupérable encore présente en staging
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo ingest add`

```text
Importe un fichier et calcule signature, SHA-256 et taille

Usage: nemo ingest add [OPTIONS] --source <SOURCE> [PATH]

Arguments:
  [PATH]  Fichier source local à importer ; l'original n'est jamais modifié

Options:
      --upload             Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --upload-tunnel      Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --source <SOURCE>    Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other
      --course <COURSE>    Cours propriétaire ; facultatif si --session est fourni
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --session <SESSION>  Séance cible ; permet de déduire le cours propriétaire
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo ingest record`

```text
Enregistre le microphone dans une séance avec des contrôles adaptés au terminal

Usage: nemo ingest record [OPTIONS] [COMMAND]

Options:
      --session <SESSION>  Séance cible ; défaut : séance active ou séance unique du contexte
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --source <SOURCE>    Provenance intellectuelle ; demandée interactivement si elle est absente
      --device <DEVICE>    Identifiant exact d'un périphérique listé par `nemo audio devices`
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug              Enregistre les événements DEBUG dans les journaux
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo ingest record devices`

```text
Liste les périphériques d'entrée audio locaux

Usage: nemo ingest record devices [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo ingest recover`

```text
Liste les captures récupérables ; l'import nécessite une sélection explicite

Usage: nemo ingest recover [OPTIONS]

Options:
      --session <SESSION>    Filtre les captures sur une séance
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --import <CAPTURE_ID>  Importe explicitement une capture par son identifiant exact
      --json                 Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo ingest discard`

```text
Supprime une capture récupérable encore présente en staging

Usage: nemo ingest discard [OPTIONS] <CAPTURE_ID>

Arguments:
  <CAPTURE_ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doc`

```text
Gestion des ressources et de leurs associations aux séances

Usage: nemo doc [OPTIONS] <COMMAND>

Commands:
  add     Ajoute un support (alias de ingest add)
  list    Liste les ressources
  show    Affiche les métadonnées d'une ressource
  open    Ouvre le fichier original d'une ressource dans l'application système
  link    Lie une ressource à une ou plusieurs séances du même cours
  unlink  Retire une association sans supprimer le fichier
  remove  Supprime définitivement une ressource, ses dérivées et ses liens
  help    Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doc add`

```text
Ajoute un support (alias de ingest add)

Usage: nemo doc add [OPTIONS] --source <SOURCE> [PATH]

Arguments:
  [PATH]  Fichier source local à importer ; l'original n'est jamais modifié

Options:
      --upload             Reçoit un seul fichier depuis un appareil du réseau local au lieu d'un chemin local
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --upload-tunnel      Expose l'import LAN via un Cloudflare Quick Tunnel HTTPS temporaire
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --source <SOURCE>    Provenance intellectuelle : professor_lecture, professor_material, exercise, lab_report, personal_note, external_reference, other
      --course <COURSE>    Cours propriétaire ; facultatif si --session est fourni
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --session <SESSION>  Séance cible ; permet de déduire le cours propriétaire
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo doc list`

```text
Liste les ressources

Usage: nemo doc list [OPTIONS]

Options:
      --all                  Affiche toutes les ressources du vault, même celles qui ne sont liées à aucune séance
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course [<COURSE>]    Limite à un cours ; sans valeur, utilise le cours courant
      --json                 Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --session [<SESSION>]  Limite à une séance ; sans valeur, utilise la séance courante
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo doc show`

```text
Affiche les métadonnées d'une ressource

Usage: nemo doc show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doc open`

```text
Ouvre le fichier original d'une ressource dans l'application système

Usage: nemo doc open [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doc link`

```text
Lie une ressource à une ou plusieurs séances du même cours

Usage: nemo doc link [OPTIONS] <RESOURCE> [SESSION]...

Arguments:
  <RESOURCE>    
  [SESSION]...  Séances cibles ; défaut : séance active

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doc unlink`

```text
Retire une association sans supprimer le fichier

Usage: nemo doc unlink [OPTIONS] <RESOURCE>

Arguments:
  <RESOURCE>  

Options:
      --session <SESSION>  Séance cible ; défaut : séance active
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo doc remove`

```text
Supprime définitivement une ressource, ses dérivées et ses liens

Usage: nemo doc remove [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo audio`

```text
Inspecte et prépare les ressources audio locales

Usage: nemo audio [OPTIONS] <COMMAND>

Commands:
  devices    Liste les périphériques d'entrée audio locaux
  inspect    Inspecte les flux et métadonnées audio d'une ressource importée
  play       Ouvre l'original ou la dernière dérivation normalisée dans l'application système
  normalize  Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR sans modifier l'original
  help       Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo audio devices`

```text
Liste les périphériques d'entrée audio locaux

Usage: nemo audio devices [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo audio inspect`

```text
Inspecte les flux et métadonnées audio d'une ressource importée

Usage: nemo audio inspect [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo audio play`

```text
Ouvre l'original ou la dernière dérivation normalisée dans l'application système

Usage: nemo audio play [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --normalized      Ouvre la dernière dérivation WAV normalisée au lieu du fichier original
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo audio normalize`

```text
Prépare une dérivation WAV PCM 16 kHz mono pour l'ASR sans modifier l'original

Usage: nemo audio normalize [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --enhance <ENHANCE>  Profil audio [default: speech] [possible values: minimal, speech, lecture-room]
      --noise-sample-seconds <SECONDS>  Préambule de bruit conservé dans le fichier (5, 10, 15 ou 20 secondes)
      --open               Ouvre la dérivation produite avec l'application système
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --open               Ouvre la dérivation produite avec l'application système
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo transcribe`

```text
Transcrit une ressource audio importée avec Whisper local

Usage: nemo transcribe [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  Référence de la ressource audio importée

Options:
      --model <MODEL_ID>     ID logique du catalogue pour cette exécution ; sinon modèle configuré sous `nemo config asr model`
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --language <LANGUAGE>  Langue prioritaire unique de cette exécution ; sinon profil du cours puis défaut global
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --threads <THREADS>    Nombre de threads CPU ponctuel (1 à 64) ; sinon valeur du Transcribe Set actif
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --prompt <PROMPT>      Contexte initial complémentaire au profil du cours
      --lexicon <LEXICON>    Fichier UTF-8 contenant un terme du lexique par ligne
      --replace-prompt       Remplace le prompt du cours au lieu de le compléter
      --replace-lexicon      Remplace le lexique du cours au lieu de le compléter
      --enhance <ENHANCE>    Profil audio : minimal, speech ou lecture-room
      --noise-sample-seconds <SECONDS>  Préambule de bruit (5, 10, 15 ou 20 secondes)
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo extract`

```text
Extrait le texte natif d'un PDF, avec OCR facultatif

Usage: nemo extract [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  Référence d'une ressource PDF importée

Options:
      --ocr                            Active l'OCR complémentaire des images intégrées et des pages à texte natif très faible
      --vault <VAULT>                  Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                           Produit une sortie JSON destinée aux scripts
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; sinon default puis fra+eng
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive                 Interdit les questions interactives ; les paramètres requis doivent être fournis
      --output <OUTPUT>                Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé
      --open                           Ouvre l'extraction dans l'application système
      --yes                            Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                           Print help
```

## `nemo find`

```text
Recherche dans les notes et contenus textuels indexés

Usage: nemo find [OPTIONS] <QUERY>

Arguments:
  <QUERY>  Termes à rechercher (tous les termes doivent correspondre)

Options:
      --limit <LIMIT>   Nombre maximal de résultats (1 à 100) [default: 10]
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo index`

```text
Maintenance de l'index de recherche local

Usage: nemo index [OPTIONS] <COMMAND>

Commands:
  rebuild  Reconstruit l'index FTS5 depuis ses documents canoniques
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo index rebuild`

```text
Reconstruit l'index FTS5 depuis ses documents canoniques

Usage: nemo index rebuild [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest`

```text
Prépare et génère les digests de cours

Usage: nemo digest [OPTIONS] <COMMAND>

Commands:
  prepare   Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé
  run       Génère un digest avec le fournisseur configuré et conserve un run à relire
  runs      Liste les runs Map-Reduce disposant de checkpoints de reprise
  resume    Reprend un run Map-Reduce interrompu dans une nouvelle tentative immuable
  plan      Explique le plan adaptatif avant génération
  estimate  Estime les composants du prompt avant génération
  usage     Affiche l'usage enregistré d'un run
  help      Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest prepare`

```text
Prépare les documents et transcriptions approuvées ; aucun LLM n'est appelé

Usage: nemo digest prepare [OPTIONS] [SESSION]

Arguments:
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options:
      --ocr                            Active l'OCR complémentaire des images intégrées et des pages PDF à texte natif très faible
      --vault <VAULT>                  Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                           Produit une sortie JSON destinée aux scripts
      --no-ocr                         Désactive l'OCR même si un default l'active
      --ocr-languages <OCR_LANGUAGES>  Langues Tesseract ; sinon default puis fra+eng
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --exclude <RESSOURCE>            Exclut une ressource liée à la séance ; option répétable
      --no-interactive                 Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                            Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                           Print help
```

## `nemo digest run`

```text
Génère un digest avec le fournisseur configuré et conserve un run à relire

Usage: nemo digest run [OPTIONS] [SESSION]

Arguments:
  [SESSION]  Référence de séance ; sinon contexte courant ou séance unique du contexte

Options:
      --provider <PROVIDER>        Identifiant du profil dans `nemo config providers`; défaut : profil sélectionné
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                       Produit une sortie JSON destinée aux scripts
      --model <MODEL>              Remplace le modèle du profil pour ce run uniquement
      --detail-level <DETAIL_LEVEL> Niveau de détail : concise, standard ou detailed ; défaut global Nemo [possible values: concise, standard, detailed]
      --packet <PACKET_REFERENCE>  Référence complète ou courte du paquet préparé ; défaut : dernier paquet préparé
      --instructions <INSTRUCTIONS> Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE> Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive             Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                        Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                       Print help
```

## `nemo digest runs`

```text
Liste les runs Map-Reduce disposant de checkpoints de reprise

Usage: nemo digest runs [OPTIONS] <COMMAND>

Commands:
  list  Liste les derniers runs Map-Reduce reprenables ou nécessitant une vérification
  show  Affiche les budgets d'un run existant
  help  Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest runs list`

```text
Liste les derniers runs Map-Reduce reprenables ou nécessitant une vérification

Usage: nemo digest runs list [OPTIONS]

Options:
      --limit <LIMIT>   [default: 20]
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest runs show`

```text
Affiche les budgets d'un run existant

Usage: nemo digest runs show [OPTIONS] <RUN_REF>

Arguments:
  <RUN_REF>  

Options:
      --budget          
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest resume`

```text
Reprend un run Map-Reduce interrompu dans une nouvelle tentative immuable

Usage: nemo digest resume [OPTIONS] <RUN_REFERENCE>

Arguments:
  <RUN_REFERENCE>  Référence courte ou complète du run Map-Reduce interrompu

Options:
      --force           Autorise une tentative supplémentaire si le plafond du job est atteint (dans la limite absolue de Nemo)
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo digest plan`

```text
Explique le plan adaptatif avant génération

Usage: nemo digest plan [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  Référence de séance ou du paquet préparé

Options:
      --explain              Affiche les marges, compteurs et raisons de décision
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --provider <PROVIDER>  Profil fournisseur à inspecter ; défaut : fournisseur digest sélectionné
      --packet <PACKET>      Paquet préparé facultatif ; défaut : dernier paquet de la séance
      --instructions <INSTRUCTIONS> Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE> Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo digest estimate`

```text
Estime les composants du prompt avant génération

Usage: nemo digest estimate [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  Référence de séance ou du paquet préparé

Options:
      --provider <PROVIDER>  
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --packet <PACKET>      
      --instructions <INSTRUCTIONS> Consigne ponctuelle qui complète le prompt Nemo
      --instructions-file <FILE> Fichier UTF-8 contenant la consigne ponctuelle (maximum 16 KiB)
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo digest usage`

```text
Affiche l'usage enregistré d'un run

Usage: nemo digest usage [OPTIONS] <RUN_REF>

Arguments:
  <RUN_REF>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo review`

```text
Consulte, corrige, approuve ou adopte les éléments d'un digest

Usage: nemo review [OPTIONS] <RUN_REFERENCE> [COMMAND]

Commands:
  approve  Approuve un élément après vérification humaine
  reject   Rejette un élément avec un motif conservé dans l'historique
  edit     Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente
  adopt    Adopte uniquement les éléments approuvés en notes Markdown versionnées
  help     Print this message or the help of the given subcommand(s)

Arguments:
  <RUN_REFERENCE>  Référence courte ou complète du run digest

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo review approve`

```text
Approuve un élément après vérification humaine

Usage: nemo review <RUN_REFERENCE> approve [OPTIONS] <ITEM_ID>

Arguments:
  <ITEM_ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo review reject`

```text
Rejette un élément avec un motif conservé dans l'historique

Usage: nemo review <RUN_REFERENCE> reject [OPTIONS] <ITEM_ID>

Arguments:
  <ITEM_ID>  

Options:
      --reason <REASON>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo review edit`

```text
Corrige le contenu, le LaTeX et/ou l'explication ; l'élément repasse en attente

Usage: nemo review <RUN_REFERENCE> edit [OPTIONS] <ITEM_ID>

Arguments:
  <ITEM_ID>  

Options:
      --content <CONTENT>          
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                       Produit une sortie JSON destinée aux scripts
      --latex <LATEX>              
      --explanation <EXPLANATION>  
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive             Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                        Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                       Print help
```

## `nemo review adopt`

```text
Adopte uniquement les éléments approuvés en notes Markdown versionnées

Usage: nemo review <RUN_REFERENCE> adopt [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo runs`

```text
Compare les runs digest immuables d'une même séance

Usage: nemo runs [OPTIONS] <COMMAND>

Commands:
  diff  Compare le run indiqué au précédent run réussi de sa séance
  help  Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo runs diff`

```text
Compare le run indiqué au précédent run réussi de sa séance

Usage: nemo runs diff [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo topics`

```text
Gère la taxonomie des notions et leurs associations

Usage: nemo topics [OPTIONS] <COMMAND>

Commands:
  list         Liste les notions du cours courant ou de --course
  new          Crée une notion canonique manuelle
  rename       Renomme une notion et conserve l'ancien nom comme alias
  merge        Fusionne une notion source dans une notion cible du même cours
  relate       Ajoute une relation orientée entre deux notions du même cours
  relations    Liste les relations entrantes et sortantes d'une notion
  attach       Associe une notion à une séance ou à une ressource
  detach       Retire une association sans supprimer la notion
  suggest      Propose des rattachements de topics pour une séance avec le fournisseur IA configuré
  suggestions  Liste les suggestions en attente ou déjà décidées
  accept       Accepte une suggestion et crée/associe le topic si nécessaire
  reject       Rejette une suggestion sans modifier la taxonomie
  help         Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo topics list`

```text
Liste les notions du cours courant ou de --course

Usage: nemo topics list [OPTIONS]

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics new`

```text
Crée une notion canonique manuelle

Usage: nemo topics new [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --course <COURSE>            Cours propriétaire ; à défaut, cours courant ou cours unique de l'année active
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                       Produit une sortie JSON destinée aux scripts
      --parent <PARENT>            Topic parent facultatif, obligatoirement du même cours
      --alias <ALIASES>            Alias de recherche ; l'option peut être répétée
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --description <DESCRIPTION>  Description courte de la notion
      --no-interactive             Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                        Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                       Print help
```

## `nemo topics rename`

```text
Renomme une notion et conserve l'ancien nom comme alias

Usage: nemo topics rename [OPTIONS] <REFERENCE> <NAME>

Arguments:
  <REFERENCE>  
  <NAME>       

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics merge`

```text
Fusionne une notion source dans une notion cible du même cours

Usage: nemo topics merge [OPTIONS] <SOURCE> <TARGET>

Arguments:
  <SOURCE>  
  <TARGET>  

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics relate`

```text
Ajoute une relation orientée entre deux notions du même cours

Usage: nemo topics relate [OPTIONS] --kind <KIND> <SOURCE> <TARGET>

Arguments:
  <SOURCE>  
  <TARGET>  

Options:
      --kind <KIND>      related_to, prerequisite_of, part_of ou contrasts_with
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course <COURSE>  
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics relations`

```text
Liste les relations entrantes et sortantes d'une notion

Usage: nemo topics relations [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics attach`

```text
Associe une notion à une séance ou à une ressource

Usage: nemo topics attach [OPTIONS] <TOPIC>

Arguments:
  <TOPIC>  

Options:
      --session <SESSION>    Séance cible ; défaut : séance active ; exclusif avec --material
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --material <MATERIAL>  Ressource cible ; exclusif avec --session
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo topics detach`

```text
Retire une association sans supprimer la notion

Usage: nemo topics detach [OPTIONS] <TOPIC>

Arguments:
  <TOPIC>  

Options:
      --session <SESSION>    Séance cible ; défaut : séance active ; exclusif avec --material
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --material <MATERIAL>  Ressource cible ; exclusif avec --session
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo topics suggest`

```text
Propose des rattachements de topics pour une séance avec le fournisseur IA configuré

Usage: nemo topics suggest [OPTIONS] [SESSION]

Arguments:
  [SESSION]  Séance cible ; sinon séance active ou séance unique du contexte

Options:
      --provider <PROVIDER>  
      --vault <VAULT>        Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                 Produit une sortie JSON destinée aux scripts
      --model <MODEL>        
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                  Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                 Print help
```

## `nemo topics suggestions`

```text
Liste les suggestions en attente ou déjà décidées

Usage: nemo topics suggestions [OPTIONS]

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --state <STATE>    pending, accepted ou rejected
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo topics accept`

```text
Accepte une suggestion et crée/associe le topic si nécessaire

Usage: nemo topics accept [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo topics reject`

```text
Rejette une suggestion sans modifier la taxonomie

Usage: nemo topics reject [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo questions`

```text
Gère la banque de questions et ses versions immuables

Usage: nemo questions [OPTIONS] <COMMAND>

Commands:
  generate  Génère des questions brouillon depuis les éléments approuvés d'un digest
  new       Crée une question en brouillon depuis un fichier JSON validé
  list      Liste les questions du cours courant ou de --course
  show      Affiche une question et toutes ses versions
  versions  Liste les versions immuables d'une question
  revise    Crée une nouvelle version brouillon sans modifier l'historique
  archive   Archive une question et toutes ses versions sans les supprimer
  help      Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo questions new`

```text
Crée une question en brouillon depuis un fichier JSON validé ou affiche un exemple

Usage: nemo questions new [OPTIONS]

Options:
      --input <INPUT>    Fichier JSON UTF-8 décrivant le contenu de la question (requis sauf avec --example)
      --example          Affiche des exemples valides pour chaque type de question
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug            Enregistre les événements DEBUG dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo questions generate`

```text
Génère des questions brouillon depuis les éléments approuvés d'un digest

Usage: nemo questions generate [OPTIONS] --run <RUN>

Options:
      --run <RUN>                  Run digest dont les éléments approuvés serviront de base
      --topic <TOPICS>             Topics acceptés à utiliser ; option répétable
      --provider <PROVIDER>        Profil fournisseur ; défaut : fournisseur sélectionné pour les digests
      --model <MODEL>              Modèle du profil pour cette génération uniquement
      --max-questions <MAX_QUESTIONS>  Nombre maximal de questions candidates ; défaut global Nemo
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur)
      --json                       Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive             Interdit les questions interactives
      --yes                        Confirme les opérations qui affichent un aperçu
  -h, --help                       Print help
```

## `nemo questions list`

```text
Liste les questions du cours courant ou de --course

Usage: nemo questions list [OPTIONS]

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --state <STATE>    draft, active, disabled ou archived
      --limit <LIMIT>    Nombre maximal de questions (1 à 500) [default: 50]
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo questions show`

```text
Affiche une question et toutes ses versions

Usage: nemo questions show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo questions versions`

```text
Liste les versions immuables d'une question

Usage: nemo questions versions [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo questions revise`

```text
Crée une nouvelle version brouillon ou affiche un exemple de fichier

Usage: nemo questions revise [OPTIONS]

Arguments:
  [REFERENCE]  Référence de la question (requise sauf avec --example)

Options:
      --input <INPUT>    Fichier JSON UTF-8 contenant le nouveau contenu complet (requis sauf avec --example)
      --example          Affiche des exemples valides pour chaque type de question
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug            Enregistre les événements DEBUG dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo questions archive`

```text
Archive une question et toutes ses versions sans les supprimer

Usage: nemo questions archive [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --course <COURSE>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo quiz`

```text
Démarre, reprend, consulte et exporte les quiz

Usage: nemo quiz [OPTIONS] [COMMAND]

Commands:
  resume       Reprend une session in_progress par référence complète ou courte
  abandon      Abandonne explicitement une session en cours
  show         Affiche une session et ses réponses enregistrées sans la modifier
  sessions     Liste les sessions récentes
  export-anki  Exporte les questions actives approuvées au format Anki TSV
  web          Démarre un quiz dans le navigateur ou sur un iPhone du réseau local
  help         Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --quiet
          Réduit les messages non essentiels
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --course <COURSE>
          Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --topic <TOPICS>
          Notion incluse ; l'option peut être répétée
      --mode <MODE>
          Mode du moteur de composition (seul le mode déterministe est disponible ici) [default: deterministic] [possible values: deterministic]
      --count <COUNT>
          Nombre de questions souhaité (1 à 100) ; défaut global Nemo
      --repeat-after-days <REPEAT_AFTER_DAYS>
          Jours minimum avant de reproposer une question déjà répondue ; défaut global Nemo
      --answer <ANSWERS>
          Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help
          Print help
```

## `nemo quiz resume`

```text
Reprend une session in_progress par référence complète ou courte

Usage: nemo quiz resume [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo quiz abandon`

```text
Abandonne explicitement une session en cours

Usage: nemo quiz abandon [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo quiz show`

```text
Affiche une session et ses réponses enregistrées sans la modifier

Usage: nemo quiz show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo quiz sessions`

```text
Liste les sessions récentes

Usage: nemo quiz sessions [OPTIONS]

Options:
      --course <COURSE>   
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --limit <LIMIT>     [default: 20]
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo quiz export-anki`

```text
Exporte les questions actives approuvées au format Anki TSV

Usage: nemo quiz export-anki [OPTIONS] --output <OUTPUT>

Options:
      --output <OUTPUT>   Fichier TSV de destination ; il doit ne pas exister
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course <COURSE>   
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --topic <TOPICS>    Filtre inclusif par notion ; option répétable
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo quiz web`

```text
Démarre un quiz dans le navigateur ou sur un iPhone du réseau local

Usage: nemo quiz web [OPTIONS]

Options:
      --lan               Autorise explicitement les connexions depuis le réseau local
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --ttl <TTL>         Durée de validité du serveur et du jeton (1 à 1440 minutes) [default: 30]
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --answer <ANSWERS>  Réponse scriptée par question (clé ou liste de clés séparées par des virgules) ; répétable
  -h, --help              Print help
```

## `nemo stats`

```text
Affiche les statistiques locales

Usage: nemo stats [OPTIONS]

Options:
      --course <COURSE>  Cours propriétaire ; à défaut, cours courant ou cours unique du contexte
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --topic <TOPICS>   Filtre inclusif par notion ; option répétable
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --sessions         Affiche aussi les sessions individuelles
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo iter`

```text
Revue humaine itérative

Usage: nemo iter [OPTIONS] [COMMAND]

Commands:
  start    Démarre une itération de revue depuis un type de propositions
  show     Affiche l'itération courante et ses derniers choix
  history  Consulte les dernières itérations, réponses et corrections humaines
  resume   Reprend l'itération suspendue à sa position sauvegardée
  pause    Suspend l'itération courante pour la reprendre plus tard
  choose   Enregistre ou remplace le choix d'un élément sans l'appliquer
  respond  Enregistre une réponse ou un avis libre pour un élément
  correct  Enregistre une correction structurée d'un élément de digest
  all      Applique le même choix provisoire à tous les éléments
  revise   Revoit les choix en conservant les dernières options sélectionnées
  confirm  Confirme le récapitulatif et applique les décisions du type de revue
  cancel   Annule l'itération ; aucun élément métier n'est modifié
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter start`

```text
Démarre une itération de revue depuis un type de propositions

Usage: nemo iter start [OPTIONS] <KIND>

Arguments:
  <KIND>  Adaptateur à revoir : topics, digest ou questions

Options:
      --session <SESSION>  
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --course <COURSE>    
      --json               Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --run <RUN>          Run de digest pour `kind=digest`
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo iter show`

```text
Affiche l'itération courante et ses derniers choix

Usage: nemo iter show [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter history`

```text
Consulte les dernières itérations, réponses et corrections humaines

Usage: nemo iter history [OPTIONS]

Options:
      --limit <LIMIT>   Nombre maximal d'itérations à afficher (1 à 100) [default: 10]
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter resume`

```text
Reprend l'itération suspendue à sa position sauvegardée

Usage: nemo iter resume [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter pause`

```text
Suspend l'itération courante pour la reprendre plus tard

Usage: nemo iter pause [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter choose`

```text
Enregistre ou remplace le choix d'un élément sans l'appliquer

Usage: nemo iter choose [OPTIONS] <ITEM> <OPTION>

Arguments:
  <ITEM>    
  <OPTION>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter respond`

```text
Enregistre une réponse ou un avis libre pour un élément

Usage: nemo iter respond [OPTIONS] <ITEM> <TEXT>

Arguments:
  <ITEM>  
  <TEXT>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter correct`

```text
Enregistre une correction structurée d'un élément de digest

Usage: nemo iter correct [OPTIONS] <ITEM>

Arguments:
  <ITEM>  

Options:
      --content <CONTENT>          
      --vault <VAULT>              Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                       Produit une sortie JSON destinée aux scripts
      --latex <LATEX>              
      --explanation <EXPLANATION>  
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive             Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                        Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                       Print help
```

## `nemo iter all`

```text
Applique le même choix provisoire à tous les éléments

Usage: nemo iter all [OPTIONS] <OPTION>

Arguments:
  <OPTION>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter revise`

```text
Revoit les choix en conservant les dernières options sélectionnées

Usage: nemo iter revise [OPTIONS] [ITEM]

Arguments:
  [ITEM]  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter confirm`

```text
Confirme le récapitulatif et applique les décisions du type de revue

Usage: nemo iter confirm [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo iter cancel`

```text
Annule l'itération ; aucun élément métier n'est modifié

Usage: nemo iter cancel [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo transcript`

```text
Consulte, récupère et corrige les transcriptions

Usage: nemo transcript [OPTIONS] <COMMAND>

Commands:
  recover    Récupère les données déjà écrites par un job ASR échoué sans relancer l'inférence
  show       Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe)
  edit       Prépare ou ouvre un document de travail ; enregistrer/fermer ne valide jamais
  path       Affiche le chemin absolu d'un document de travail
  validate   Valide explicitement le document principal et crée une révision approuvée
  reconcile  Réévalue la quarantaine et réintègre les corrections valides sans approuver le principal
  help     Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo transcript recover`

```text
Récupère le JSON Whisper brut d'un job échoué sans relancer l'inférence

Usage: nemo transcript recover [OPTIONS] <JOB_REFERENCE>

Arguments:
  <JOB_REFERENCE>  Référence courte ou complète du job de transcription échoué/interrompu

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur)
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo transcript show`

```text
Affiche ou exporte la dernière version approuvée (ou le brut si aucune révision n'existe)

Usage: nemo transcript show [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments:
  <REFERENCE>
          Référence du matériau audio ; pour compatibilité, le job peut précéder le run

  [LEGACY_RUN_REFERENCE]
          Référence courte ou complète du run Whisper (ancienne syntaxe job run)

Options:
      --format <FORMAT>
          Format d'affichage ou d'export

          Possible values:
          - text: Texte lisible avec horodatages
          - srt:  Sous-titres SubRip
          - vtt:  Sous-titres WebVTT
          - json: Objet JSON complet (brouillon courant et métadonnées de provenance)
          
          [default: text]

      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur)
          
          [env: NEMO_VAULT=]

      --json
          Produit une sortie JSON destinée aux scripts

      --output <OUTPUT>
          Exporte vers un nouveau fichier ; un fichier existant n'est jamais écrasé

      --open
          Ouvre le fichier exporté avec l'application système associée

      --quiet
          Réduit les messages non essentiels

      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis

      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord

  -h, --help
          Print help (see a summary with '-h')
```

## `nemo transcript edit`

```text
Prépare ou ouvre un document de travail ; enregistrer/fermer ne valide jamais

Usage: nemo transcript edit [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Arguments:
  <REFERENCE>             Référence du matériau audio ; pour compatibilité, le job peut précéder le run
  [LEGACY_RUN_REFERENCE]  Référence courte ou complète du run Whisper (ancienne syntaxe job run)

Options:
      --editor <EDITOR>      Exécutable de l'éditeur ; sinon NEMO_EDITOR, VISUAL, EDITOR puis l'application système sont consultés
      --editor-arg <EDITOR_ARG>  Argument répété transmis à l'éditeur (par ex. --wait)
      --quarantine           Ouvre le document de quarantaine plutôt que le document principal
      --vault <VAULT>        Chemin du vault Nemo
      --json                 Produit une sortie JSON destinée aux scripts
      --quiet                Masque les progressions et notifications non essentielles via le renderer
      --info                 Enregistre les événements INFO dans les journaux
      --no-interactive       Interdit les questions interactives
      --yes                  Confirme les opérations qui affichent un aperçu
  -h, --help                 Print help
```

Le document de travail persiste sous `.nemo/transcript-workspaces/` dans le
vault. Sa sauvegarde ou la fermeture de l'éditeur ne crée aucune révision.
Nemo accepte un éditeur explicite, `NEMO_EDITOR`, `VISUAL`, `EDITOR` ou
l'application système associée. `--editor` choisit l'exécutable et
`--editor-arg` peut être répété pour transmettre ses arguments.

## `nemo transcript path`

```text
Affiche le chemin absolu d'un document de travail, sans ouvrir d'éditeur

Usage: nemo transcript path [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Options:
      --quarantine  Retourne le document de quarantaine plutôt que le principal
```

Le document est préparé s'il n'existe pas. Le chemin affiché peut être ouvert
manuellement dans n'importe quel éditeur compatible.

## `nemo transcript validate`

```text
Vérifie et approuve explicitement le document principal, puis crée une nouvelle révision

Usage: nemo transcript validate [OPTIONS] <REFERENCE> [LEGACY_RUN_REFERENCE]

Options:
      --document <DOCUMENT>  Document édité ; par défaut le brouillon Nemo du run
```

La commande relit le document depuis le disque, vérifie sa provenance et les
invariants de transcription. Seule cette opération crée une révision approuvée.

## `nemo transcript reconcile`

```text
Réévalue la quarantaine et réintègre les blocs valides sans approuver le transcript principal

Usage: nemo transcript reconcile <REFERENCE> [LEGACY_RUN_REFERENCE]

Options: (aucune)
```

La commande utilise le document de quarantaine persistant fourni par
`nemo transcript path <RESOURCE> --quarantine`. Les corrections valides
rejoignent le document principal, les corrections invalides restent en
quarantaine. Une commande `validate` séparée est nécessaire pour approuver le
résultat principal.

## `nemo build`

```text
Compile un document PDF ou consulte le catalogue de construction

Usage: nemo build [OPTIONS] [SESSION] [COMMAND]

Arguments:
  [SESSION]  Référence d'une séance ; sinon contexte courant ou séance unique du contexte

Options:
      --format <FORMAT>              Format demandé : pdf pour compiler, typst pour écrire la source [default: pdf] [possible values: pdf, typst]
      --vault <VAULT>                Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                         Produit une sortie JSON destinée aux scripts
      --profile <PROFILE>            Profil pédagogique ; défaut : understanding [default: understanding] [possible values: essential, understanding, practice, exam, complete]
      --include <INCLUDE>            Catégories à inclure à la place du profil
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --exclude <EXCLUDE>            Catégories à retirer du profil
      --no-interactive               Interdit les questions interactives ; les paramètres requis doivent être fournis
      --detail-level <DETAIL_LEVEL>  Variante de contenu à sélectionner sans modifier le contenu canonique [default: standard] [possible values: compact, standard, detailed]
      --yes                          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --open                         Ouvre le fichier produit avec l'application système associée
      --output <OUTPUT>              Écrit un nouveau fichier de sortie ; sans cette option, le PDF utilise un nom Nemo unique
      --theme <THEME>                Thème personnalisé installé via `nemo pdf theme init`
      --theme-file <THEME_FILE>      Charge un thème TOML local sans template personnalisé
  -h, --help                         Print help

Commands:
  list-builds    Liste les fichiers déjà construits et enregistrés pour un cours
  list-elements  Affiche le catalogue PDF d'une séance sans lancer de rendu
  help           Print this message or the help of the given subcommand(s)
```

## `nemo build list-builds`

```text
Liste les fichiers déjà construits et enregistrés pour un cours

Usage: nemo build list-builds [OPTIONS] --course <COURSE>

Options:
      --course <COURSE>  Référence du cours à inspecter
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug            Enregistre les événements DEBUG dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo build list-elements`

```text
Affiche le catalogue PDF d'une séance sans lancer de rendu

Usage: nemo build list-elements [OPTIONS] [SESSION]

Arguments:
  [SESSION]  Référence d'une séance ; sinon contexte courant ou séance unique du contexte

Options:
      --profile <PROFILE>            Profil pédagogique utilisé pour présenter la sélection [possible values: essential, understanding, practice, exam, complete]
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --include <INCLUDE>            Catégories à inclure à la place du profil
      --json            Produit une sortie JSON destinée aux scripts
      --exclude <EXCLUDE>            Catégories à retirer du profil
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --detail-level <DETAIL_LEVEL>  Variante de contenu à sélectionner sans modifier le contenu canonique [possible values: compact, standard, detailed]
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

`nemo build list-builds --course <cours>` liste les sorties PDF et Typst cataloguées, leur disponibilité et leur commande `nemo open`. `nemo build list-elements [séance]` montre le catalogue de contenu avant rendu. Les nouvelles sorties sont cataloguées automatiquement; les fichiers créés avant cette fonctionnalité ou en dehors de `nemo build` ne sont pas ajoutés rétroactivement.

## `nemo pdf`

```text
Gère les thèmes PDF Typst

Usage: nemo pdf [OPTIONS] <COMMAND>

Commands:
  theme  Gère les thèmes Typst stockés dans la configuration utilisateur
  help   Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo pdf theme`

```text
Gère les thèmes Typst stockés dans la configuration utilisateur

Usage: nemo pdf theme [OPTIONS] <COMMAND>

Commands:
  list      Liste les thèmes installés
  init      Crée un nouveau thème de départ sans écraser un thème existant
  validate  Valide le thème et compile un document de démonstration complet
  demo      Génère un PDF complet avec le renderer intégré ou un template installé
  help      Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo pdf theme list`

```text
Liste les thèmes installés

Usage: nemo pdf theme list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo pdf theme init`

```text
Crée un nouveau thème de départ sans écraser un thème existant

Usage: nemo pdf theme init [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo pdf theme validate`

```text
Valide le thème et compile un document de démonstration complet

Usage: nemo pdf theme validate [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo pdf theme demo`

```text
Génère un PDF complet avec le renderer intégré ou un template installé

Usage: nemo pdf theme demo [OPTIONS] [NAME]

Arguments:
  [NAME]  Thème installé à prévisualiser ; absent, le renderer intégré est utilisé

Options:
      --output <OUTPUT>  Chemin du PDF à créer ; sans cette option, un nom Nemo est choisi
      --open              Ouvre le PDF après sa création
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --quiet             Masque les progressions et notifications non essentielles via le renderer
      --info              Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help              Print help
```

## `nemo jobs`

```text
Consulte et pilote les traitements enregistrés

Usage: nemo jobs [OPTIONS] <COMMAND>

Commands:
  list    Liste les jobs récents
  show    Affiche un job et son historique de tentatives
  retry   Remet en file un job échoué ou interrompu
  cancel  Annule un job en attente ou en cours
  help    Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo jobs list`

```text
Liste les jobs récents

Usage: nemo jobs list [OPTIONS]

Options:
      --state <STATE>   Filtre les jobs par état
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --limit <LIMIT>   Nombre maximal de jobs (1 à 100) [default: 20]
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo jobs show`

```text
Affiche un job et son historique de tentatives

Usage: nemo jobs show [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo jobs retry`

```text
Remet en file un job échoué ou interrompu

Usage: nemo jobs retry [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo jobs cancel`

```text
Annule un job en attente ou en cours

Usage: nemo jobs cancel [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo backup`

```text
Crée, liste et vérifie les sauvegardes

Usage: nemo backup [OPTIONS] [COMMAND]

Commands:
  list    Liste les sauvegardes du vault sans recalculer leurs empreintes
  verify  Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde
  help    Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --exclude-media   Exclut explicitement les fichiers médias d'origine et les dérivations audio
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --verify          Relit indépendamment le manifest et vérifie les empreintes après la copie
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo backup list`

```text
Liste les sauvegardes du vault sans recalculer leurs empreintes

Usage: nemo backup list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo backup verify`

```text
Vérifie le manifest, les SHA-256 et l'inventaire d'une sauvegarde

Usage: nemo backup verify [OPTIONS] <REFERENCE>

Arguments:
  <REFERENCE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo restore`

```text
Prévalide ou restaure un snapshot

Usage: nemo restore [OPTIONS] --to <DESTINATION> <BACKUP_PATH>

Arguments:
  <BACKUP_PATH>  Chemin du dossier de sauvegarde (contenant manifest.json et payload/)

Options:
      --to <DESTINATION>  Nouveau dossier de destination ; il doit ne pas exister
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --dry-run           Vérifie manifest, empreintes, configuration, migrations et index sans créer la destination
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help              Print help
```

## `nemo history`

```text
Consulte et gère l'historique Git du vault

Usage: nemo history [OPTIONS] [-- <GIT_ARGUMENTS>...] [COMMAND]

Commands:
  status      Affiche l'état du dépôt du vault
  log         Liste les derniers jalons Git
  diff        Affiche les différences depuis REF, ou depuis le dernier commit
  checkpoint  Crée un commit des seuls artefacts versionnables autorisés
  sync        Envoie les commits vers l'upstream configuré après aperçu et confirmation
  restore     Copie un artefact versionné vers une nouvelle destination, sans écrasement
  help        Print this message or the help of the given subcommand(s)

Arguments:
  [GIT_ARGUMENTS]...  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo history status`

```text
Affiche l'état du dépôt du vault

Usage: nemo history status [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo history log`

```text
Liste les derniers jalons Git

Usage: nemo history log [OPTIONS]

Options:
      --limit <LIMIT>   Nombre d'entrées à afficher (1 à 100) [default: 20]
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo history diff`

```text
Affiche les différences depuis REF, ou depuis le dernier commit

Usage: nemo history diff [OPTIONS] [REFERENCE]

Arguments:
  [REFERENCE]  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo history checkpoint`

```text
Crée un commit des seuls artefacts versionnables autorisés

Usage: nemo history checkpoint [OPTIONS]

Options:
      --message <MESSAGE>  Message du commit ; par défaut, un message daté est généré
      --vault <VAULT>      Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json               Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive     Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help               Print help
```

## `nemo history sync`

```text
Envoie les commits vers l'upstream configuré après aperçu et confirmation

Usage: nemo history sync [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo history restore`

```text
Copie un artefact versionné vers une nouvelle destination, sans écrasement

Usage: nemo history restore [OPTIONS] --to <DESTINATION> <REFERENCE> <PATH>

Arguments:
  <REFERENCE>  
  <PATH>       

Options:
      --to <DESTINATION>  
      --vault <VAULT>     Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json              Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive    Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes               Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help              Print help
```

## `nemo config`

```text
Configuration utilisateur et configuration du vault

Usage: nemo config [OPTIONS] <COMMAND>

Commands:
  show       
  defaults   Consulte et modifie les choix par défaut, séparés du contexte courant
  providers  Gère les profils LLM dans la configuration utilisateur, hors du vault
  help       Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config show`

```text
Usage: nemo config show [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config defaults`

```text
Consulte et modifie les choix par défaut, séparés du contexte courant

Usage: nemo config defaults [OPTIONS] <COMMAND>

Commands:
  show   Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté)
  list   Liste les clés prises en charge, leurs types et leurs contraintes
  set    Définit un default ; pour digest.provider, VALUE est un identifiant de profil
  reset  Efface un default ; sans clé, efface toute la table
  help   Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config defaults list`

```text
Liste les clés prises en charge, leurs types et leurs contraintes

Usage: nemo config defaults list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

Cette commande fonctionne sans vault initialisé et affiche les clés modifiables,
leurs types, les valeurs autorisées et les contraintes. Les clés `digest.model`
et `digest.max_output_tokens` y sont signalées comme obsolètes et non modifiables.

## `nemo config defaults show`

```text
Affiche les valeurs configurées et le fournisseur effectif (ou l'ambiguïté)

Usage: nemo config defaults show [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config defaults set`

```text
Définit un default ; pour digest.provider, VALUE est un identifiant de profil

Usage: nemo config defaults set [OPTIONS] <KEY> <VALUE>

Arguments:
  <KEY>    
  <VALUE>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config defaults reset`

```text
Efface un default ; sans clé, efface toute la table

Usage: nemo config defaults reset [OPTIONS] [KEY]

Arguments:
  [KEY]  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers`

```text
Gère les profils LLM dans la configuration utilisateur, hors du vault

Usage: nemo config providers [OPTIONS] <COMMAND>

Commands:
  list                    Liste les profils sans tester leur connectivité
  inspect                 Inspecte le contrat de capacités complet d'un profil
  add                     Ajoute ou met à jour un profil fournisseur
  remove                  Supprime un profil ; les identifiants conservés dans le trousseau ne sont pas supprimés
  use                     Sélectionne le fournisseur utilisé par défaut
  set-fallbacks           Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne
  set-context-limit       Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil
  set-model-limits        Déclare les capacités techniques du modèle associé au profil
  set-tokenizer           Configure le backend tokenizer et ses métadonnées locales pour un provider
  set-request-accounting  Configure les surcoûts du format de requête et le comptage multimodal
  set-digest-ratios       Modifie les ratios de calcul one-shot/Map-Reduce propres à un profil
  set-runtime             Configure les limites RPM/TPM, la concurrence et le cooldown d'un profil
  set-credential          Enregistre un identifiant dans le trousseau système via une saisie masquée
  credential-status       Vérifie la disponibilité de l'identifiant sans afficher sa valeur
  remove-credential       Supprime l'identifiant d'un profil du trousseau système
  help                    Print this message or the help of the given subcommand(s)

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers list`

```text
Liste les profils sans tester leur connectivité

Usage: nemo config providers list [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers inspect`

```text
Inspecte le contrat de capacités complet d'un profil

Usage: nemo config providers inspect [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers add`

```text
Ajoute ou met à jour un profil fournisseur

Usage: nemo config providers add [OPTIONS] --kind <KIND> --model <MODEL> <ID>

Arguments:
  <ID>  Identifiant local stable (par exemple openai-main ou ollama-local)

Options:
      --kind <KIND>
          Type : anthropic, gemini, openai, openai-compatible, ollama ou llama-cpp
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --model <MODEL>
          Identifiant exact du modèle sur le fournisseur choisi
      --base-url <BASE_URL>
          URL racine facultative ; utile pour les API compatibles OpenAI et les serveurs locaux
      --allow-insecure-http
          Autorise HTTP non chiffré pour cet endpoint distant de confiance [alias: --force-http]
      --quiet
          Réduit les messages non essentiels
      --api-key-env <API_KEY_ENV>
          Nom de variable d'environnement contenant la clé API, jamais la clé elle-même
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --timeout-seconds <TIMEOUT_SECONDS>
          Délai maximal en secondes (1 à 600) [default: 120]
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --max-context-tokens <MAX_CONTEXT_TOKENS>
          Taille de contexte maximale déclarée pour ce modèle
      --max-supported-output-tokens <MAX_SUPPORTED_OUTPUT_TOKENS>
          Capacité maximale de sortie déclarée par le fournisseur pour ce modèle
      --temperature <TEMPERATURE>
          Température (0 à 2) [default: 0.2]
      --default
          Définit ce profil comme fournisseur par défaut
  -h, --help
          Print help
```

## `nemo config providers remove`

```text
Supprime un profil ; les identifiants conservés dans le trousseau ne sont pas supprimés

Usage: nemo config providers remove [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers use`

```text
Sélectionne le fournisseur utilisé par défaut

Usage: nemo config providers use [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers set-fallbacks`

```text
Définit les profils alternatifs dans l'ordre ; sans --fallback, efface la chaîne

Usage: nemo config providers set-fallbacks [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --fallback <FALLBACK_PROFILES>  
      --vault <VAULT>                 Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json                          Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive                Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes                           Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help                          Print help
```

## `nemo config providers set-context-limit`

```text
Modifie la limite de contexte déclarée sans remplacer les autres réglages du profil

Usage: nemo config providers set-context-limit [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --tokens <TOKENS>  
      --vault <VAULT>    Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json             Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive   Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes              Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help             Print help
```

## `nemo config providers set-model-limits`

```text
Déclare les capacités techniques du modèle associé au profil

Usage: nemo config providers set-model-limits [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --max-context-tokens <MAX_CONTEXT_TOKENS>
          
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --max-input-tokens <MAX_INPUT_TOKENS>
          
      --max-output-capacity-tokens <MAX_OUTPUT_CAPACITY_TOKENS>
          
      --quiet
          Réduit les messages non essentiels
      --context-accounting <CONTEXT_ACCOUNTING>
          shared-window ou separate-input-output
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --context-utilization-percent <CONTEXT_UTILIZATION_PERCENT>
          Pourcentage maximal de contexte utilisable (1 à 100)
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --output-utilization-percent <OUTPUT_UTILIZATION_PERCENT>
          Pourcentage maximal de sortie utilisable (1 à 100)
      --max-estimation-error-percent <MAX_ESTIMATION_ERROR_PERCENT>
          Incertitude maximale autorisée pour un estimateur non exact
      --context-safety-reserve-tokens <CONTEXT_SAFETY_RESERVE_TOKENS>
          Réserve fixe non allouable côté contexte/entrée
      --output-safety-reserve-tokens <OUTPUT_SAFETY_RESERVE_TOKENS>
          Réserve fixe non allouable côté sortie
  -h, --help
          Print help
```

## `nemo config providers set-tokenizer`

```text
Configure le backend tokenizer et ses métadonnées locales pour un provider

Usage: nemo config providers set-tokenizer [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --backend <BACKEND>
          
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --encoding <ENCODING>
          
      --json
          Produit une sortie JSON destinée aux scripts
      --quiet
          Réduit les messages non essentiels
      --tokenizer-file <TOKENIZER_FILE>
          
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --revision <REVISION>
          
      --sha256 <SHA256>
          
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --counting-scope <COUNTING_SCOPE>
          
      --allow-estimator-fallback <ALLOW_ESTIMATOR_FALLBACK>
          [possible values: true, false]
      --uncertainty-percent <UNCERTAINTY_PERCENT>
          
  -h, --help
          Print help
```

## `nemo config providers set-request-accounting`

```text
Configure les surcoûts du format de requête et le comptage multimodal

Usage: nemo config providers set-request-accounting [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --fixed-overhead-tokens <FIXED_OVERHEAD_TOKENS>
          
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --per-message-overhead-tokens <PER_MESSAGE_OVERHEAD_TOKENS>
          
      --per-tool-overhead-tokens <PER_TOOL_OVERHEAD_TOKENS>
          
      --quiet
          Réduit les messages non essentiels
      --multimodal-accounting <MULTIMODAL_ACCOUNTING>
          
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help
          Print help
```

## `nemo config providers set-digest-ratios`

```text
Modifie les ratios de calcul one-shot/Map-Reduce propres à un profil

Usage: nemo config providers set-digest-ratios [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --context-overhead-divisor <CONTEXT_OVERHEAD_DIVISOR>
          
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --single-shot-input-context-divisor <SINGLE_SHOT_INPUT_CONTEXT_DIVISOR>
          
      --quiet
          Réduit les messages non essentiels
      --single-shot-output-capacity-divisor <SINGLE_SHOT_OUTPUT_CAPACITY_DIVISOR>
          
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --single-shot-output-compression-divisor <SINGLE_SHOT_OUTPUT_COMPRESSION_DIVISOR>
          
      --map-input-context-divisor <MAP_INPUT_CONTEXT_DIVISOR>
          
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --map-overlap-divisor <MAP_OVERLAP_DIVISOR>
          
      --map-output-capacity-divisor <MAP_OUTPUT_CAPACITY_DIVISOR>
          
      --reduce-input-context-divisor <REDUCE_INPUT_CONTEXT_DIVISOR>
          
      --reduce-output-capacity-divisor <REDUCE_OUTPUT_CAPACITY_DIVISOR>
          
      --reduce-output-group-balance-divisor <REDUCE_OUTPUT_GROUP_BALANCE_DIVISOR>
          
      --reduce-fan-in-divisor <REDUCE_FAN_IN_DIVISOR>
          
      --output-escalation-multiplier <OUTPUT_ESCALATION_MULTIPLIER>
          
      --tokens-per-byte-numerator <TOKENS_PER_BYTE_NUMERATOR>
          
      --tokens-per-byte-denominator <TOKENS_PER_BYTE_DENOMINATOR>
          
  -h, --help
          Print help
```

## `nemo config providers set-runtime`

```text
Configure les limites RPM/TPM, la concurrence et le cooldown d'un profil

Usage: nemo config providers set-runtime [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --rpm <RPM>
          
      --vault <VAULT>
          Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json
          Produit une sortie JSON destinée aux scripts
      --tpm <TPM>
          
      --concurrency <CONCURRENCY>
          
      --quiet
          Réduit les messages non essentiels
      --cooldown-base-seconds <COOLDOWN_BASE_SECONDS>
          
      --no-interactive
          Interdit les questions interactives ; les paramètres requis doivent être fournis
      --cooldown-max-seconds <COOLDOWN_MAX_SECONDS>
          
      --yes
          Confirme les opérations qui affichent un aperçu et demandent normalement un accord
      --clear-rpm
          Retire la limite RPM
      --clear-tpm
          Retire la limite TPM
  -h, --help
          Print help
```

## `nemo config providers set-credential`

```text
Enregistre un identifiant dans le trousseau système via une saisie masquée

Usage: nemo config providers set-credential [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers credential-status`

```text
Vérifie la disponibilité de l'identifiant sans afficher sa valeur

Usage: nemo config providers credential-status [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo config providers remove-credential`

```text
Supprime l'identifiant d'un profil du trousseau système

Usage: nemo config providers remove-credential [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo open`

```text
Ouvre une ressource Nemo par identifiant ou un chemin (syntaxe historique)

Usage: nemo open [OPTIONS] <TARGET>

Arguments:
  <TARGET>  Identifiant court/complet d'une ressource Nemo ou chemin existant

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --debug           Enregistre les événements DEBUG dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

## `nemo doctor`

```text
Diagnostique l'environnement et, s'il existe, le vault

Usage: nemo doctor [OPTIONS]

Options:
      --full            Ajoute une entrée informative sans lancer de benchmark ni de traitement lourd
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```

`nemo doctor` exécute toujours les contrôles système du catalogue `nemo-deps`,
même avant l'initialisation d'un vault. Si aucun vault n'existe, un statut
informatif indique que les contrôles propres au vault sont reportés et suggère
`nemo setup` ou `nemo init`. Lorsqu'un vault existe et peut être ouvert, les
contrôles internes (écriture, espace disque et SQLite) sont également exécutés.
Un vault existant mais invalide reste une erreur, mais n'empêche pas les contrôles
système de s'exécuter. En JSON, l'absence de vault est représentée par le statut
`not_configured` et ne provoque pas à elle seule un code de sortie en échec.
Un outil absent est présenté selon son importance et la résolution possible pour
la plateforme : un outil optionnel n'est pas une erreur
bloquante, et les prérequis de build ne sont affichés que lorsqu'ils sont
nécessaires. Pour installer les éléments manquants, utilise
`nemo deps install --needed` ou `--all` après avoir consulté le plan.

## `nemo today`

```text
Vue locale de la journée

Usage: nemo today [OPTIONS]

Options:
      --vault <VAULT>   Chemin du vault Nemo (défaut : répertoire de données utilisateur) [env: NEMO_VAULT=]
      --json            Produit une sortie JSON destinée aux scripts
      --quiet           Masque les progressions et notifications non essentielles via le renderer
      --info            Enregistre les événements INFO dans les journaux
      --no-interactive  Interdit les questions interactives ; les paramètres requis doivent être fournis
      --yes             Confirme les opérations qui affichent un aperçu et demandent normalement un accord
  -h, --help            Print help
```
