# Nemo

Assistant académique local-first, Rust, CLI d'abord. Ce dépôt couvre les fondations des Phases 0 à 2, l'extraction documentaire de la Phase 3, les fonctions de digest/LLM et de taxonomie avec revue humaine de la Phase 4, la banque de questions et les quiz déterministes de la Phase 5, ainsi que le quiz web local, l'import temporaire depuis un appareil du réseau, les sauvegardes, l'export PDF et l'historisation Git.

> La spécification complète est conservée dans `docs/specification/`. En cas d'écart, le contrat validé prévaut ; toute modification de contrat doit être explicite et documentée.

## État des incréments

Fondations Phase 0 livrées :

- workspace Rust modulaire ; crates fondatrices (`domain`, `core`, `store`, `vault`, `app`, `cli`), crate transversal `nemo-config` et crates spécialisés `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-llm`, `nemo-export`, `nemo-web` et `nemo-quiz` ;
- identifiants UUIDv7 et premières entités métier ;
- configuration TOML non secrète et création du vault ;
- SQLite, migrations versionnées, clés étrangères, WAL, FTS5 et recherche d'intégrité ;
- création/liste/consultation/activation des années, cours et séances ;
- sélection persistée du contexte courant et historique `last` / `@N` ;
- `nemo init`, `doctor`, `config show`, `year`, `course`, `session`, `use`, `today`, `status` ;
- scripts de contrôle, CI et documentation de contribution.

Premier incrément Phase 1 livré :

- inspection de signatures de fichiers (PDF, images, audio, Office, texte) ;
- import explicite `ingest add` / `doc add`, empreinte SHA-256 et taille ;
- copie atomique des originaux dans le vault et manifeste `metadata.json` ;
- déduplication par empreinte au sein d'un cours ;
- associations ressource–séance many-to-many, idempotentes et limitées au cours propriétaire ;
- commandes `doc list`, `doc show`, `doc open`, `doc link` et `doc unlink`. `doc list` affiche les ressources de la séance courante, puis du cours courant à défaut ; `doc list --all` parcourt toute la bibliothèque, y compris les ressources sans séance. Les filtres `--session` et `--course` acceptent une référence ou reprennent le contexte courant.

Incréments Phase 2 livrés après le POC ASR initial : contexte initial et lexique facultatifs pour Whisper (Patch 007), progression observable des traitements FFmpeg/Whisper et sortie NDJSON (Patch 008), puis correction humaine des segments avec révisions approuvées immuables et indexation FTS5 mise à jour (Patch 009).

Consulter la transcription effective (dernière révision approuvée, ou transcript brut si aucune révision n'existe) et l'exporter :

```bash
nemo transcript show <resource-ref>
nemo transcript edit <resource-ref>
nemo transcript show <job-ref> <run-ref>
nemo transcript show <job-ref> <run-ref> --format srt --output cours.srt
nemo transcript show <job-ref> <run-ref> --format vtt --output cours.vtt
nemo transcript show <job-ref> <run-ref> --format srt --output cours.srt --open
nemo --json transcript show <job-ref> <run-ref>
```

La forme normale utilise simplement la référence du matériau audio ; Nemo retrouve automatiquement son job/run Whisper réussi le plus récent. La forme historique `<job-ref> <run-ref>` reste acceptée. `transcript edit` ouvre la révision courante dans l'éditeur et enregistre une nouvelle révision automatiquement approuvée ; le JSON brut reste immuable. L'export refuse d'écraser un fichier existant. `--open` ouvre explicitement le fichier exporté avec l'application système associée et exige `--output`. `--json` produit l'objet complet avec les références de provenance.

Phase 3 (patchs 012, 023 et 024) : extraction PDF par page via Poppler, jobs/runs immuables, artefacts versionnés et indexation FTS5. Avec `--ocr`, Nemo détecte les pages qui contiennent des images intégrées et OCRise ces images séparément ; les pages sans image et avec très peu de texte natif peuvent être rendues puis OCRisées comme dérivation de page. `nemo extract <resource-ref> [--ocr]` conserve les blocs `native` et `ocr` séparément, signale les chevauchements textuels possibles et ne supprime que les doublons normalisés sûrs. L'option reste désactivée par défaut et `--output` n'écrase jamais un fichier existant.

Préparation et génération du digest (patchs 013–018, 034–041) : `nemo digest prepare` assemble les sources approuvées ; le budget adaptatif compte la requête structurée complète avec un tokenizer/estimateur local configuré au profil, puis choisit One-Shot ou Map-Reduce et persiste les checkpoints et usages. `nemo digest plan --explain`, `estimate`, `runs show --budget` et `usage` exposent les décisions avant/après génération. Les runs restent immuables et un digest valide demeure `needs_review`. `run` et `resume` affichent maintenant un spinner avec l'étape courante et un historique récent dans le terminal. Voir [le guide du moteur Digest](./docs/DIGEST_ADAPTIVE_BUDGET.md) et la [référence exhaustive de toutes les commandes et options](./docs/CLI_REFERENCE.md). Le backend Gemini local n'est pas revendiqué ; le protocole Gemini distant reste disponible.

Revue et adoption (patch 020) : `nemo review <run-ref>` affiche les éléments, leurs preuves et leurs états. `approve <item-id>`, `reject <item-id> [--reason ...]` et `edit <item-id> [--content ...] [--latex ...] [--explanation ...]` créent une nouvelle révision immuable de revue ; toute correction, même après approbation/rejet, repasse obligatoirement en attente. `nemo review <run-ref> adopt` écrit une note Markdown versionnée ne contenant que les éléments approuvés et l'indexe dans FTS5. Le JSON du digest généré n'est jamais modifié, et une réadoption identique est idempotente.

Export PDF pédagogique (patchs 061–066) : `nemo build list-elements <session-ref>` inspecte les catégories approuvées ; `nemo build <session-ref> --format pdf [--profile exam] [--output support.pdf] [--theme academic] [--open]` compile un PDF du digest approuvé et peut l'ouvrir explicitement. Sans `--output`, le nom `nemo-<référence-courte-de-séance>.pdf` est utilisé ; chaque PDF est accompagné de son manifeste `*.pdf.manifest.json` et ni l'un ni l'autre n'est écrasé. Le manifeste JSON trace le digest, la révision, la sélection, la version Typst, les titres/identifiants de ressources ainsi que les empreintes du PDF, du thème/template et des assets. Le compilateur Typst doit être installé séparément et accessible dans `PATH`. `nemo build list-builds --course <course-ref>` liste les builds catalogués. `nemo pdf theme init|list|validate` gère les thèmes locaux sous la configuration utilisateur ; `--theme-file` applique un thème TOML au renderer intégré.

Les listes et les principales vues dédiées (diagnostic, sauvegardes, périphériques audio, quiz et revues) utilisent des tableaux ou des libellés structurés ; `--json` conserve les données structurées destinées aux scripts. Les couleurs sont désactivées avec `NO_COLOR`. Pour ouvrir explicitement un autre fichier existant, utilise `nemo open <chemin>` ; Nemo refuse les répertoires et les liens symboliques et ne passe jamais par un shell. L'harmonisation des vues restantes est en cours.

Historique Git : `nemo history status`, `nemo history log --limit 20` et `nemo history diff [REF]` consultent le dépôt propre au vault. `nemo history checkpoint [--message "..."]` n'inclut que les métadonnées et documents texte explicitement autorisés (configuration non secrète, prompts/schémas, manifestes, notes Markdown adoptées) ; il exclut la base `.nemo`, les médias et les fichiers binaires. Il affiche les fichiers retenus/exclus et demande confirmation ; en mode non interactif, passe `--yes` après avoir examiné l'aperçu. Les changements déjà indexés bloquent le checkpoint afin qu'ils ne soient pas committés par surprise.

`nemo history sync` actualise le remote upstream configuré, présente la destination et les commits, puis demande confirmation avant le push ; `--yes` confirme explicitement en mode non interactif. `nemo history restore <REF> <CHEMIN> --to <NOUVEAU_FICHIER>` copie un artefact texte autorisé vers une destination hors du vault qui ne doit pas déjà exister. `--json` fournit des objets structurés pour ces commandes Nemo ; l'option reste refusée avec le passthrough `nemo history -- <arguments Git>`, exécuté sans shell depuis la racine du vault. Git doit être installé et le vault doit être la racine de son propre dépôt ; initialise-le au besoin avec `nemo history -- init`.

`nemo doctor` indique l'espace disponible sur le volume du vault. Les copies d'import, sauvegarde et restauration sont prévalidées contre l'espace disponible ; pour sauvegarde/restauration, l'estimation ajoute 5 % et 4 Kio par fichier afin de tenir compte des métadonnées et allocations. Les opérations dont la taille ne peut pas être estimée à l'avance (par exemple une capture de durée ouverte) restent dépendantes de l'espace disponible pendant leur exécution.

Comparaison des générations (patch 027) : `nemo runs diff <run-ref>` compare un run validé au précédent run réussi de la même séance. Les éléments sont rapprochés uniquement par leur ID : un ID nouveau est un ajout, un ID absent est une suppression et un ID commun dont le contenu/provenance change est une modification. La comparaison affiche également les ressources disponibles dans chaque paquet, celles effectivement citées, le pourcentage entier de couverture et les variations du nombre de preuves. Les runs échoués sont ignorés pour le choix du précédent ; aucune donnée, revue, note ou sélection courante n'est modifiée. `--json` fournit le rapport complet. Si aucun run antérieur valide n'existe, la commande échoue explicitement.

Revue humaine itérative (patchs 033 et 041) : `nemo iter start topics --session <session-ref>`, `nemo iter start questions --course <course-ref>` ou `nemo iter start digest --run <run-ref>` démarre un parcours interactif. Pour chaque proposition, Nemo présente le résumé, les détails/preuves, les options possibles et le dernier choix. Les choix restent provisoires jusqu'au récapitulatif. `nemo iter respond <item-ref> "avis"` conserve une réponse libre ; `nemo iter correct <item-ref> --content ... [--latex ...] [--explanation ...]` prépare une correction de digest ; `nemo iter all accept` (topics), `nemo iter all approve` (digest/questions) applique un choix commun compatible avec tous les éléments. Au récapitulatif, `nemo iter revise [item-ref]` conserve les derniers choix, `nemo iter confirm --yes` applique les décisions, `nemo iter pause` suspend et `nemo iter resume` reprend au même point. Une seule itération peut être ouverte/suspendue par vault. Les mutations métier ne se produisent qu'après confirmation ; les réponses et payloads sont gardés dans l'itération. Voir `docs/REVIEW_ITERATIONS.md` pour le contrat des adaptateurs.

Taxonomie des topics (patchs 028 et 032) : `nemo topics new <nom> [--course <cours>] [--parent <topic>] [--alias <alias>...] [--description <texte>]` crée une notion canonique dans le cours courant (ou le cours unique de l'année active). `nemo topics list [--course <cours>]` liste les notions. Les références sont résolues par UUID/préfixe court, nom, slug ou alias, sans ambiguïté silencieuse. `rename` conserve l'ancien nom et l'ancien slug comme alias ; `merge <source> <cible>` fusionne de manière transactionnelle le nom, le slug et les alias, associations séance/ressource, liens de questions, relations et suggestions référant à la source, puis retire cette dernière. `relate <source> <cible> --kind related_to|prerequisite_of|part_of|contrasts_with` crée une relation manuelle approuvée ; `relations <topic>` la consulte. `attach <topic> --session <séance>` et `attach <topic> --material <ressource>` associent une notion à une cible du même cours ; `detach` retire seulement l'association. La taxonomie est propre à chaque cours ; les cours archivés refusent la création/édition, les relations et les nouvelles associations, mais autorisent le retrait d'une association existante. Les relations restent distinctes de la hiérarchie parent/enfant. `nemo topics suggest <session-ref> [--provider <profile-id>] [--model <model-id>]` demande ensuite à un fournisseur configuré des propositions strictement limitées aux topics du cours et aux sources du paquet préparé. Chaque proposition porte une confiance indicative, une raison et des preuves vérifiables ; les références hors périmètre, citations absentes et nouveaux labels en collision sont rejetés. `nemo topics suggestions [--course <cours>] [--state pending|accepted|rejected]` consulte la file ; `accept <suggestion-ref>` crée/associe explicitement le topic et `reject <suggestion-ref>` conserve le rejet. Aucune taxonomie n’est modifiée avant acceptation humaine ; une association manuelle préexistante conserve sa provenance et sa confiance n’est pas remplacée par le score IA.

Exemples :

```bash
nemo topics new "Régularisation" --alias penalty --description "Contrôle de la complexité"
nemo topics new "Régularisation L2" --parent regularisation
nemo topics list
nemo topics relate regularisation validation --kind prerequisite_of
nemo topics attach regularisation --session <session-ref>
nemo topics attach regularisation --material <material-ref>
nemo topics relations regularisation
nemo topics merge regularisation-l2 regularisation
# Suggestions IA : génération, revue, puis décision explicite
nemo topics suggest <session-ref>
nemo topics suggestions --state pending
nemo topics accept <suggestion-ref>
nemo topics reject <suggestion-ref>

# Revue interactive générique
nemo iter start topics --session <session-ref>
nemo iter start questions --course <course-ref>
nemo iter start digest --run <run-ref>
nemo iter respond <item-ref> "Conserver cette nuance"
nemo iter pause
nemo iter resume
nemo iter history --limit 10
nemo iter confirm --yes
```

Contrat multi-fournisseurs (patchs 015–017) : le crate `nemo-llm` définit le port LLM, le contrat du digest, les profils et les adaptateurs indépendants du domaine. Les protocoles intégrés couvrent Anthropic/Claude, Gemini, OpenAI, les API compatibles OpenAI, Ollama et llama.cpp. Les profils et le fournisseur par défaut sont stockés séparément du vault dans le répertoire de configuration utilisateur (`providers.toml`). Seuls le nom de variable d'environnement et les paramètres non secrets y figurent ; aucune clé API n'est acceptée en argument CLI ni écrite dans le TOML.

Exemples de profils :

```bash
# API Anthropic / Claude
export ANTHROPIC_API_KEY="..."
nemo config providers add claude-main --kind anthropic --model <model-id> --api-key-env ANTHROPIC_API_KEY --default

# API Google / Gemini
export GEMINI_API_KEY="..."
nemo config providers add gemini-main --kind gemini --model <model-id> --api-key-env GEMINI_API_KEY

# OpenAI et services exposant une API compatible OpenAI
export OPENAI_API_KEY="..."
nemo config providers add openai-main --kind openai-compatible --model <model-id> --api-key-env OPENAI_API_KEY
nemo config providers add compatible-remote --kind openai-compatible --model <model-id> --base-url https://<provider-host>/v1 --api-key-env PROVIDER_API_KEY

# Runtimes locaux
nemo config providers add ollama-local --kind ollama --model <local-model-id>
nemo config providers add llama-local --kind llama-cpp --model <local-model-id> --base-url http://127.0.0.1:8080/v1

nemo config providers list
nemo config providers use ollama-local

# Pour un profil distant : saisie masquée, confirmation, stockage dans le trousseau système
nemo config providers set-credential claude-main
nemo config providers credential-status claude-main
nemo config providers remove-credential claude-main
```

Les profils décrivent le protocole et le modèle. Les adaptateurs HTTP natifs (Anthropic, Gemini, OpenAI, compatible OpenAI, Ollama et llama.cpp) sont intégrés et testés via des serveurs HTTP simulés. Une API qui ne respecte aucun protocole pris en charge nécessitera un nouvel adaptateur `LlmProvider`, sans modifier les entités ni le domaine. Les endpoints distants exigent HTTPS ; HTTP n'est accepté que sur loopback pour les runtimes locaux. Les identifiants sont pris en charge par le trousseau système et par variable d'environnement.

Les identifiants sont résolus d'abord depuis le trousseau système (Secret Service sous Linux), puis depuis la variable configurée avec `--api-key-env`. Attention : `--api-key-env` ne stocke pas une clé ; il enregistre seulement le nom d'une variable de repli. `set-credential` saisit la valeur sans l'afficher, l'enregistre puis la relit pour vérifier le stockage ; elle n'est placée ni dans les arguments, ni dans `providers.toml`. `credential-status` indique si la source effective est le trousseau, l'environnement ou aucune source, sans afficher le secret. `remove-credential` retire uniquement l'entrée du trousseau. Sous Linux, Nemo utilise directement le backend Secret Service D-Bus ; le trousseau de session doit être disponible et déverrouillé.

Les fonctions d'ingestion, de recherche, de transcription locale, d'extraction PDF/OCR, de digest avec revue, de taxonomie, de banque de questions, de quiz, de sauvegarde/restauration, d'export PDF et d'historique Git sont implémentées. « Implémenté » ne signifie pas que tous les parcours ont déjà été validés sur les appareils et documents réels de l'utilisateur. Restent notamment les essais du transfert depuis téléphone/ordinateur, de la capture micro, les mesures comparatives ASR, des PDF réels et de leur rendu, de la restauration d'une sauvegarde déplacée, du trousseau système sur la machine cible et du parcours web sur téléphone. Le débruitage et la gestion académique (devoirs, échéances, notes et tableau de bord) ne font pas partie des fonctions livrées ; la gestion académique reste reportée à une branche ultérieure.

## Prérequis

- Linux (Ubuntu 24.04 est la cible initiale ; Fedora est également utilisé pour le développement) ;
- Rust avec `rustfmt` et `clippy` (Edition 2024 ; MSRV déclarée 1.85) ;
- Git ;
- FFmpeg et FFprobe dans `PATH` pour les commandes `nemo audio` et `nemo transcribe` ;
- `alsa-lib-devel` et `pkgconf-pkg-config` sur Fedora, ou `libasound2-dev` et `pkg-config` sur Ubuntu, pour compiler le backend CPAL ALSA ;
- `whisper-cli` dans `PATH` et un modèle GGML téléchargé explicitement pour `nemo transcribe` ;
- `pdftotext` (Poppler) pour `nemo extract` et `nemo digest prepare` ; `pdfimages`, `pdftoppm` et `tesseract` avec les données `fra`/`eng` sont nécessaires pour les commandes `extract` ou `digest prepare` quand `--ocr` est activé ;
- CMake, un compilateur C/C++ et Git uniquement pour construire whisper.cpp avec le script fourni ;
- Python 3 facultatif pour certains scripts/outils de développement.

FFmpeg/FFprobe et `whisper-cli` ne sont pas requis pour compiler le workspace. Ils sont nécessaires à l'inspection/normalisation et à la transcription locale. Poppler, Tesseract, Typst et les runtimes LLM sont des outils externes : ils ne sont pas compilés ni installés par Nemo, et seuls les parcours qui les utilisent en ont besoin.

## Installation et mise à jour (Linux)

Depuis un clone du dépôt, l'installateur compile la CLI en mode release (`--locked`) et l'installe pour l'utilisateur courant dans `~/.local/bin/nemo`, sans `sudo` :

```bash
./scripts/install.sh
nemo --version
```

Il ajoute `~/.local/bin` au démarrage du shell utilisateur (Bash, Zsh ou Fish) si nécessaire ; ouvre un nouveau terminal après l'installation. `--no-path` désactive cette modification si ton environnement gère déjà le `PATH`. Le script remplace atomiquement le binaire Nemo existant après compilation réussie et installe la copie versionnée de `config/defaults.json` dans `~/.local/share/nemo/defaults.json` (ou `$XDG_DATA_HOME/nemo/`). Il n'installe pas Whisper, FFmpeg, Poppler, Typst ni de modèle IA.

Pour mettre à jour l'installation, récupère d'abord la révision voulue dans le clone, puis relance `./scripts/install.sh`. Le script construit le checkout courant et ne fait pas de `git pull` automatique, afin de ne pas écraser des modifications locales. Le dépôt ne publie pas encore de tags ni de releases binaires : l'installation compile donc depuis les sources ; le téléchargement d'un binaire GitHub Release n'est pas encore disponible.

## Premier démarrage et configuration

Pour un usage normal, commence par `setup` plutôt que par `init`. Dans un terminal où le binaire `nemo` est installé, lance :

```bash
nemo setup
```

Si tu utilises le dépôt sans binaire installé, lance la même commande depuis la racine du workspace avec `cargo run -p nemo-cli -- setup --vault "$HOME/Documents/NemoVault"`.

L'assistant guide la création ou l'ouverture d'un vault, le choix du fuseau horaire pour un nouveau vault et, si souhaité, la configuration d'un profil IA. Un fournisseur est facultatif : import, organisation, recherche, audio/ASR local (avec les outils requis), quiz et sauvegardes peuvent être utilisés sans fournisseur IA. Un fournisseur est nécessaire pour générer un digest ou demander des suggestions IA.

Exemple sans fournisseur IA :

```bash
nemo setup --vault "$HOME/Documents/NemoVault"
nemo doctor
```

Exemple de configuration non interactive et reproductible :

```bash
nemo --no-interactive setup \
  --vault "$HOME/Documents/NemoVault" \
  --timezone Africa/Porto-Novo \
  --skip-provider
```

Pour configurer également un fournisseur, l'identifiant du modèle dépend du fournisseur et doit être exact :

```bash
nemo setup --vault "$HOME/Documents/NemoVault" \
  --provider anthropic --model <identifiant-exact-du-modele> --default-provider
```

En mode interactif, l'assistant propose aussi, pour les fournisseurs distants, de saisir la clé de façon masquée et de l'enregistrer dans le trousseau système ; cette étape est facultative (réponds « non » si la variable d'environnement est déjà configurée). Pour ajouter/remplacer la clé plus tard, utilise `nemo config providers set-credential anthropic-main` ; la commande demande la clé deux fois sans l'afficher. En mode non interactif, définis la variable d'environnement référencée par `--api-key-env` via le gestionnaire de secrets de ton environnement. **Ne place jamais une clé dans les arguments d'une commande, le README ou un fichier TOML.** Pour Ollama ou llama.cpp, installe et démarre d'abord le runtime local et télécharge/charge le modèle ; l'option `--base-url` permet de préciser un endpoint local ou compatible.

`setup` ne teste pas l'accès réseau ni la validité distante d'un modèle : le premier appel IA les vérifiera. `nemo doctor --full` contrôle les dépendances disponibles localement. Un vault déjà créé conserve son fuseau horaire ; `setup --timezone` est réservé aux nouveaux vaults. Les profils déjà configurés sont conservés. Pour consulter ou changer la configuration plus tard, utilise `nemo config show`, `nemo config providers list` et `nemo config defaults show`.

## Démarrage depuis les sources

Depuis la racine du dépôt :

```bash
./scripts/bootstrap-check.sh
cargo generate-lockfile
./scripts/check-crate-names.sh  # requis avant publication ; nécessite Internet
cargo fmt --all
./scripts/verify.sh

# Initialiser un vault de développement
cargo run -p nemo-cli -- init --vault "$HOME/Documents/NemoVault"
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doctor

# Démonstration Phase 0
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" year new 2026-2027
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" year use 2026-2027
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" course new "Apprentissage automatique"
# Copier les références courtes affichées
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" session new --course <course-ref> --date 2026-11-06
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" use <session-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" today

# Importer un support sans modifier l'original
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" ingest add ~/Downloads/support.pdf --source professor_material --session <session-ref>
# Importer un rapport de TP depuis le téléphone (un fichier, tous formats dont audio)
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" ingest add --upload --source lab_report --session <session-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" ingest add --upload --upload-tunnel --source lab_report --session <session-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc list --course <course-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc list
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc list --all
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc open <resource-ref>

# Supprimer un lien ou une ressource définitivement
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc unlink <resource-ref> [--session <session-ref>]
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" --yes doc remove <resource-ref>

# Supprimer une capture non importée encore en staging
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" --yes ingest discard <capture-id>

# Extraction PDF par page ; l'OCR reste explicite et facultatif
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" extract <resource-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" extract <resource-ref> --ocr --output extraction.txt
cargo run -p nemo-cli -- --json --vault "$HOME/Documents/NemoVault" extract <resource-ref> --ocr --output extraction.json
```

Après `ingest add` ou `doc add`, la sortie pretty affiche la référence courte et les champs de la ressource dans un tableau `Champ` / `Valeur`. Les objets et tableaux imbriqués sont développés récursivement en chemins comme `material.metadata.topic` ou `material.metadata.tags[0]`; les longues valeurs sont renvoyées à la ligne. `--json` conserve la sortie JSON complète pour les scripts.

`--upload` expose temporairement la page d'import sur le réseau local. `--upload-tunnel` ajoute un HTTPS public via Cloudflare Quick Tunnel pour importer depuis un autre réseau ; il faut que `cloudflared` soit installé et disponible dans `PATH`. Aucun compte ni domaine n'est requis. Le lien est limité à un transfert unique, porte un jeton dans le fragment URL et disparaît avec le tunnel dès la fin ou l'expiration.

Sur Linux, macOS ou Windows, Nemo fournit un installateur explicite de `cloudflared` :

```bash
./scripts/install-cloudflared.sh
cloudflared --version
nemo ingest add --upload --upload-tunnel --source professor_material --session <session-ref>
```

Le script ne télécharge rien sans être lancé explicitement. Linux utilise le binaire officiel correspondant à l'architecture dans `~/.local/bin`, macOS utilise Homebrew et Windows utilise `winget`. Les Quick Tunnels Cloudflare sont temporaires et sont coupés à la fin de l'import.

À la fin des imports, transcriptions et extractions, Nemo affiche la prochaine action utile avec les références disponibles. Les ressources voisines de la séance courante sont proposées pour éviter de chercher leurs références manuellement. Une transcription reste à valider explicitement avec `nemo transcript edit <resource-ref>` avant utilisation par un digest.

`nemo extract` n'affiche plus tout le texte dans le terminal par défaut : il conserve un artefact JSON dans le vault et affiche un résumé. `--output FICHIER` exporte une représentation textuelle, `--open` ouvre l'artefact ou l'export dans l'application système.

`nemo init` crée uniquement un vault vide, sans année, cours, séance, ressource ou donnée de démonstration. `nemo setup --vault <chemin>` et `nemo init --vault <chemin>` enregistrent ce chemin comme vault utilisateur par défaut dans `defaults.toml`. `--vault <chemin>` reste prioritaire pour une commande isolée.

`NEMO_VAULT` peut remplacer `--vault`. Sans ces deux options, Nemo utilise le répertoire de données utilisateur renvoyé par `directories`.

L'ordre de l'aide principale suit désormais le flux d'utilisation : initialisation, année/cours/séance, contexte, import, traitement audio/PDF, recherche, digest/revue, quiz, export et diagnostics. Les sous-commandes suivent le même principe et les références importantes sont rappelées après les opérations réussies.

La provenance `exercise` désigne un énoncé ou support de TP ; `lab_report` désigne un compte rendu et ses résultats. Ces catégories restent distinctes dans les ressources et le paquet transmis au digest. `ingest add --upload` (également disponible avec `doc add`) remplace le chemin local : Nemo affiche une URL et un QR à usage unique pour le réseau local. Le navigateur ne choisit aucune provenance et n'impose aucun filtre de format ; il envoie un seul fichier, y compris un enregistrement audio. La taille maximale est de 512 Mio, le lien expire après 15 minutes et le serveur s'arrête après réception. Nemo reprend ensuite l'import normal, détecte le format par signature et associe le fichier à la provenance/cible fournies dans la commande.

### Sortie JSON

Ajoute `--json` pour les intégrations shell :

```bash
nemo --vault "$HOME/Documents/NemoVault" --json year list
nemo --json --vault "$HOME/Documents/NemoVault" today
```

`--json` est destiné aux scripts et conserve une sortie structurée ; sans cette option, Nemo privilégie les sorties lisibles. `NO_COLOR` désactive les couleurs.

### Référence de toutes les commandes CLI

Cette liste couvre les commandes et sous-commandes déclarées par la CLI. Les options exactes sont données par `nemo <commande> --help` ; les options globales (`--vault`/`NEMO_VAULT`, `--json`, `--quiet`, `--no-interactive` et `--yes`) sont également décrites par `nemo --help`.

| Commande | Actions et sous-commandes |
|---|---|
| `setup` | Assistant de création du vault, fuseau et profil IA facultatif ; voir le parcours ci-dessus. |
| `init`, `doctor`, `open` | Initialise un vault ; diagnostique l'environnement (`--full` pour les contrôles spécialisés) ; ouvre explicitement un fichier local. |
| `backup` | `backup` crée une sauvegarde ; `backup list` catalogue les sauvegardes ; `backup verify <ref>` vérifie un snapshot. |
| `restore` | Prévalide ou restaure une sauvegarde dans un nouveau dossier. |
| `history` | `history status`, `history log`, `history diff`, `history checkpoint`, `history sync`, `history restore` ; `nemo history -- <arguments-git>` transmet aussi directement des arguments à Git. |
| `config` | `config show` ; `config defaults show`, `config defaults set`, `config defaults reset` ; `config providers list`, `config providers add`, `config providers remove`, `config providers use`, `config providers set-credential`, `config providers remove-credential`. Les secrets ne sont jamais des arguments de commande. |
| `year` | `year new`, `year list`, `year use`, `year show`. |
| `course` | `course new`, `course list`, `course show`, `course rename`, `course archive`. |
| `session` | `session new`, `session list`, `session show`, `session rename`, `session archive`. |
| `use`, `status`, `today` | `use` sélectionne le contexte ; `status` affiche l'état courant ; `today` affiche la vue du jour. |
| `context` | `context show` consulte le contexte courant ; `context clear` l'efface. |
| `ingest` | `ingest add` importe depuis un chemin local ou `--upload` ; `ingest record` capture l'audio dans la séance active ; `ingest recover` récupère une capture ; `ingest discard` supprime le staging non importé. |
| `doc` | `doc add`, `doc list`, `doc show`, `doc open`, `doc link`, `doc unlink` gèrent les ressources ; `doc list` affiche la séance courante, puis le cours courant à défaut, et `doc list --all` toute la bibliothèque ; `--session` et `--course` reprennent leur référence dans le contexte s'ils sont écrits sans valeur ; `doc remove` supprime définitivement une ressource, ses dérivées et ses liens. |
| `find`, `index` | `find` recherche du contenu indexé ; `index rebuild` reconstruit l'index FTS5. |
| `audio` | `audio devices`, `audio inspect`, `audio normalize`. |
| `transcribe`, `extract` | `transcribe` transcrit une ressource audio avec Whisper local ; `extract` extrait un PDF, avec OCR facultatif. |
| `digest` | `digest prepare` assemble le contexte ; `digest run` demande une génération au fournisseur configuré. |
| `review` | `review <run-ref>` affiche un run ; `review approve`, `review reject`, `review edit`, `review adopt` gèrent la revue humaine et l'adoption. |
| `runs` | `runs diff` compare les runs digest d'une séance. |
| `topics` | `topics list`, `topics new`, `topics rename`, `topics merge`, `topics relate`, `topics relations`, `topics attach`, `topics detach`, `topics suggest`, `topics suggestions`, `topics accept`, `topics reject`. |
| `questions` | `questions new`, `questions list`, `questions show`, `questions versions`, `questions revise`, `questions archive`. |
| `quiz` | `quiz` démarre un quiz ; `quiz resume`, `quiz abandon`, `quiz show`, `quiz sessions`, `quiz export-anki`, `quiz web`. |
| `stats` | `stats` affiche les statistiques locales par question et notion. |
| `iter` | Démarre ou pilote une revue persistante : `iter start`, `iter show`, `iter history`, `iter resume`, `iter pause`, `iter choose`, `iter respond`, `iter correct`, `iter all`, `iter revise`, `iter confirm`, `iter cancel`. |
| `transcript` | `transcript show` consulte/exporte une transcription ; `transcript edit` crée une révision corrigée sans modifier le run brut. |
| `jobs` | `jobs list`, `jobs show`, `jobs retry`, `jobs cancel` consultent et pilotent les traitements. |
| `build`, `pdf` | `build` liste les éléments ou génère un export PDF/Typst ; `pdf theme init`, `pdf theme list`, `pdf theme validate` gèrent les thèmes. |
| `help` | Affiche l'aide globale ou celle d'une commande. |

Guides détaillés : [fournisseurs IA et identifiants](docs/LLM_PROVIDERS.md), [defaults applicatifs](docs/DEFAULTS_CONFIGURATION.md), [audit des valeurs par défaut](docs/DEFAULTS_AUDIT.md), [defaults utilisateur et contexte](docs/CLI_DEFAULTS_AND_CONTEXT.md), [topics](docs/TOPICS.md), [revues itératives](docs/REVIEW_ITERATIONS.md), [questions](docs/QUESTIONS.md), [moteur de quiz](docs/QUIZ_ENGINE.md), [export PDF](docs/PDF_EXPORT_MODEL.md) et [validation E2E](docs/E2E_VALIDATION.md). Ces guides expliquent les flux spécialisés ; l'aide `--help` reste la référence pour chaque option.

## Structure

```text
.
├── config/
│   └── defaults.json   # valeurs initiales centralisées et versionnées
├── schemas/
│   └── defaults.schema.json
├── templates/
│   ├── default.typ     # template Typst livré pour les thèmes PDF
│   └── nemo-kit.typ    # kit de rendu Typst intégré
├── crates/
│   ├── nemo-config/   # chargement unique, validation et cache des defaults
│   ├── nemo-domain/    # entités et invariants métier ; aucune dépendance infrastructure
│   ├── nemo-core/      # ports / contrats applicatifs
│   ├── nemo-store/     # SQLite, migrations, repositories
│   ├── nemo-vault/     # chemins, TOML, fichiers, empreintes
│   ├── nemo-media/     # adaptateurs média locaux FFmpeg/FFprobe
│   ├── nemo-asr/       # adaptateur ASR externe whisper-cli
│   ├── nemo-docs/      # extraction PDF native et OCR conditionnel
│   ├── nemo-llm/       # port LLM, contrats structurés et validation des preuves
│   ├── nemo-quiz/      # sélection déterministe, plans et correction QCM
│   ├── nemo-export/    # sélection et export Typst/PDF
│   ├── nemo-web/       # quiz web local et import temporaire
│   ├── nemo-app/       # cas d'usage et orchestration
│   └── nemo-cli/       # binaire `nemo`
├── docs/               # architecture, CLI, configuration, contrat, protocole de patch
├── scripts/            # contrôles exécutables localement
└── .github/workflows/  # CI
```

## Flux de contribution par patch

Depuis un clone Git du dépôt, crée une branche dédiée à chaque incrément :

```bash
git switch -c patch/<slug>
```

Pour chaque incrément :

```bash
./scripts/git-new-patch.sh <slug>
# Modifier le code pour un seul objectif contractuel
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
./scripts/patch-report.sh
./scripts/git-finish-patch.sh "feat(scope): description courte"
```

Le workflow de patch n'exécute pas `cargo fmt` et ne reformate pas automatiquement les fichiers. Le formatage peut être fait lors d'une opération dédiée, après accord explicite. Puis transmettre le résultat complet de `./scripts/patch-report.sh` (et la sortie des tests en cas d'échec) dans la conversation. On analyse avant de préparer le patch suivant. Ne fusionne pas un patch qui échoue aux contrôles.

Voir `docs/IMPLEMENTATION_WORKFLOW.md` pour le protocole précis et les commandes de retour.

## Tests E2E et validation utilisateur

Le parcours CLI automatisé utilise un vault temporaire et n'appelle aucun fournisseur externe :

```bash
cargo test -p nemo-cli --test e2e
```

Il couvre la création du contexte académique, l'import/recherche d'un texte, la revue d'une question, un quiz, puis backup, vérification, prévalidation et restauration. La procédure complète, ses limites et les essais manuels restant à réaliser sont décrits dans [docs/E2E_VALIDATION.md](./docs/E2E_VALIDATION.md).

## Données et confidentialité

Le vault sépare les sources et artefacts versionnables de sa base active : `.nemo/state.sqlite3` est exclu de Git. Les defaults applicatifs sont livrés dans `config/defaults.json` et installés dans le répertoire de données Nemo ; les profils fournisseurs et les préférences de l'utilisateur restent dans sa configuration locale, séparément du vault. Les identifiants sont lus depuis le trousseau système, avec repli possible vers la variable d'environnement configurée ; aucune clé API ne doit être placée dans un TOML, une commande ou le vault. Les adaptateurs réseau intégrés sont Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama et llama.cpp. Les originaux importés ne sont jamais modifiés.

## Publication open source

Le dépôt inclut une CI GitHub Actions, un guide de contribution, un code de conduite, une politique de sécurité et un changelog. Avant d'annoncer une première release publique, il reste notamment à choisir et ajouter explicitement une licence, activer le signalement privé des vulnérabilités GitHub, vérifier les droits de redistribution des dépendances/outils/modèles documentés et exécuter la matrice de validation de release. La liste des contrôles est tenue dans [docs/OPEN_SOURCE_RELEASE_CHECKLIST.md](docs/OPEN_SOURCE_RELEASE_CHECKLIST.md).

## Licence du projet

La licence de distribution de Nemo n'est pas définie par le cahier des charges. Aucun octroi de licence n'est présumé dans ce dépôt ; choisir explicitement une licence et ajouter le fichier `LICENSE` avant toute publication ou redistribution. Le champ `license` des manifests Cargo ne doit être renseigné qu'après cette décision.


## Audio local (Phase 2 — incréments 010-A à 010-C)

Lister les sources d'entrée visibles par le système :

```bash
nemo audio devices
nemo --json audio devices

# Capture interactive liée à la séance active (ou unique du contexte)
nemo ingest record [--session <session-ref>] [--source professor_lecture]

# Lister les captures récupérables, puis importer une capture choisie
nemo ingest recover
nemo ingest recover --import <capture-id>
nemo --json ingest recover --session <session-ref>
```

L'identifiant stable est fourni par le backend lorsque disponible. Le moteur CPAL, le writer WAV
crash-safe et l'orchestration avec jobs/runs/vault sont implémentés. `record` demande la provenance si elle manque, exige un terminal et
une confirmation avant l'ouverture du microphone ; `recover` liste les artefacts abandonnés et
n'importe qu'après sélection explicite. Les captures en pause, partielles ou prêtes sont récupérées
sans réécrire le run d'origine. Les validations automatisées C2 passent sur l'environnement de développement ; un test avec microphone réel
reste à effectuer sur Fedora. Les benchmarks ASR et l'évaluation du débruitage restent
également requis pour clôturer la Phase 2.

## Recherche locale (Phase 1)

Les fichiers texte importés sont indexés localement dans SQLite FTS5. La recherche est
accent-insensible, déterministe et ne contacte aucun fournisseur IA ou service réseau.

```bash
nemo find "régularisation L2" --limit 10
nemo index rebuild
```

Les contenus de fichiers texte de plus de 2 Mio ne sont pas copiés dans l'index ; leur nom
et leurs métadonnées restent recherchables. Les PDF, audios et documents binaires ne sont
indexés en contenu qu'après leur extraction/transcription dans les phases dédiées.


## Traitements (fondation Patch 004)

Les jobs sont persistés dans SQLite, indépendamment du statut résumé d'une séance. Une tentative démarre par un run distinct ; les runs antérieurs ne sont jamais supprimés lors d'un retry.

```bash
nemo jobs list
nemo jobs list --state failed
nemo jobs show <job-ref>
nemo jobs retry <job-ref>
nemo jobs cancel <job-ref>
```

La commande `retry` remet en file uniquement un job `failed` ou `interrupted`, si sa limite de tentatives n'est pas atteinte. À la migration, un job historique resté `running` devient `interrupted`, car l'ancien schéma ne conservait pas de résultat d'exécution vérifiable. La normalisation audio, la transcription et l'extraction documentaire utilisent les jobs/runs persistés. Un pipeline générique qui orchestre automatiquement toutes les étapes de traitement n'est pas exposé par la CLI.


## Audio local — fondation Phase 2 (Patch 005)

Les ressources audio importées peuvent être inspectées avec FFprobe, puis préparées pour
l'ASR avec FFmpeg. La normalisation écrit un nouveau WAV PCM signé 16 kHz mono dans le
vault ; le fichier source et sa copie originale restent intacts. Chaque normalisation crée
un job/run auditable et un manifeste de dérivation.

`nemo audio play` ouvre l'original avec l'application système. Avec `--normalized`, il ouvre
la dernière dérivation normalisée pour comparer avant/après. Les presets `speech` et
`broadcast` utilisent une chaîne FFmpeg déterministe (filtre passe-haut/bas-haut, bruit,
normalisation du volume) ; `passthrough` conserve le WAV interopérable sans amélioration.

```bash
nemo audio inspect <resource-ref>
nemo audio normalize <resource-ref>
nemo audio normalize <resource-ref> --enhance speech --open
nemo audio play <resource-ref>
nemo audio play <resource-ref> --normalized
nemo jobs list
nemo jobs show <job-ref>
```

FFmpeg et FFprobe doivent être installés et accessibles dans `PATH`. La présence des outils
est contrôlée par `nemo doctor`. Le Patch 005 ne capture pas le micro et ne réalise aucun
débruitage ; la transcription via whisper.cpp est fournie par le Patch 006 ci-dessous.


## Transcription locale (Patch 006)

Le crate `nemo-asr` appelle `whisper-cli` comme processus externe. Le domaine et `nemo-core` ne dépendent d'aucun type Whisper ni binding FFI. `nemo transcribe` prépare d'abord une dérivation WAV PCM signé 16 bits, mono, 16 kHz avec `nemo-media`, puis enregistre un job/run de transcription distinct. Le JSON brut de Whisper et l'artefact canonique segmenté sont conservés séparément dans `derived/transcripts/run-<id>/`. Les empreintes SHA-256 du modèle, du WAV et de la sortie brute sont enregistrées ; les fichiers source ne sont jamais utilisés comme destination. Le texte des segments est indexé dans FTS5 sous la cible `transcript` pour `nemo find` ; comme les textes importés, les transcriptions très volumineuses ne sont pas copiées intégralement dans l'index.

Construction locale de whisper.cpp (version upstream épinglée par défaut à `v1.9.5`) et téléchargement explicite d'un modèle :

```bash
./scripts/install-whisper.cpp.sh
./scripts/download-whisper-model.sh small-q5_1
```

Si `whisper-cli` ou un modèle a déjà été installé/téléchargé ailleurs, recherche-les avant de reconstruire ou télécharger à nouveau :

```bash
./scripts/find-whisper.sh
# Pour chercher dans tout le dossier personnel (recherche potentiellement longue)
./scripts/find-whisper.sh --search-home
```

Le script examine le `PATH`, les emplacements définis par les scripts d'installation/téléchargement Nemo et les dossiers usuels ; il affiche les commandes pour ajouter le binaire au `PATH` et configurer le modèle détecté. `--search-dir <dossier>` permet d'ajouter un emplacement précis.

Le téléchargement des poids n'est jamais automatique lors de `nemo init`, `doctor`, de la compilation ou d'une commande `transcribe`. Pour transcrire, indique un modèle :

```bash
nemo transcribe <audio-ref> --model "$HOME/.cache/nemo/models/whisper/ggml-small-q5_1.bin" --language auto --threads 4
```

`NEMO_WHISPER_MODEL` peut remplacer `--model`. Les langues acceptées sont `auto` ou un code ISO de deux/trois lettres. L'option de threads est réglable ; sa valeur par défaut n'est pas un résultat de benchmark. `nemo doctor` vérifie la présence de `whisper-cli`.

Whisper.cpp fournit une progression native via `--print-progress` et Nemo transforme ces pourcentages en barre moderne avec temps écoulé et reste estimé. Lors des phases de chargement ou de validation sans pourcentage connu, un spinner et un chronomètre restent actifs. FFmpeg émet aussi ses pourcentages de conversion natifs quand ils sont disponibles.

Le Patch 006 valide l'intégration logicielle et la traçabilité, mais ne fixe pas encore de modèle par défaut ni de promesse de vitesse. Il reste à mesurer `base` et `small-q5_1` sur plusieurs extraits représentatifs de cours (français clair, vocabulaire technique, bruit de salle), à comparer la qualité avec une référence corrigée et à relever le RTF et la mémoire sur la machine cible. Whisper.cpp est épinglé au tag officiel `v1.9.5` ; les poids de modèle sont des fichiers distincts dont les conditions d'utilisation doivent être vérifiées indépendamment.

### Digest IA

```bash
nemo digest prepare <session-ref>
nemo digest run <session-ref> [--provider <profile-id>] [--model <model-id>] [--packet <packet-ref>]
nemo digest plan <session-ref> --explain
nemo digest estimate <session-ref>
nemo digest runs show <run-ref> --budget
nemo digest usage <run-ref>
```

La génération utilise un profil fournisseur configuré (`nemo config providers`) et crée un run immuable qui reste à valider humainement. Le plan mesure les requêtes structurées complètes avec le tokenizer local configuré, inclut instructions, schéma et overhead déclaré, puis choisit `single_shot` ou Map-Reduce selon les budgets sûrs. Les tailles Map et les groupes Reduce sont ajustés aux limites et à l'estimation de sortie du profil. Les preuves du digest final sont résolues depuis le paquet préparé et tous les éléments restent `needs_review`. Les compteurs approximatifs exposent leur incertitude ; les tokenizers locaux fichier sont vérifiés par empreinte SHA-256.

Les runs Map-Reduce récupérables sont consultables et reprenables explicitement :

```bash
nemo digest runs list
nemo digest runs list --limit 50
nemo digest resume <run-ref>
```

La reprise crée une nouvelle tentative du même job, conserve l'ancienne tentative et réutilise les checkpoints valides. Elle refuse une configuration fournisseur/routage ou un paquet qui diffère du run d'origine. `digest usage` expose les compteurs d'entrée/sortie, les durées, les raisons de fin et les percentiles de calibration disponibles, sans conserver le contenu des prompts dans ces statistiques. Le détail des garanties et limites (backends exacts disponibles, quotas runtime en mémoire du processus, tests synthétiques) est décrit dans [l'audit du pipeline digest](docs/DIGEST_PIPELINE_AUDIT.md).

### Extraction PDF versionnée

`nemo extract` crée maintenant un job de type `extraction` et un run distincts. L'artefact
JSON est conservé sous `derived/extractions/run-<id>/extraction.json` à côté de la
ressource ; il contient l'empreinte du PDF, les options utilisées et le résultat page par
page. L'original est re-vérifié après extraction et n'est jamais modifié. Le texte extrait
est indexé sous le type `extraction` dans FTS5 et peut être retrouvé avec `nemo find`.

```bash
nemo extract <resource-ref> --ocr
nemo jobs list
nemo jobs show <job-ref>
nemo find "régularisation L2"
```

L'option OCR reste désactivée par défaut. Quand elle est activée, les images intégrées
aux pages mixtes sont extraites individuellement par `pdfimages` et soumises à Tesseract :
le texte natif n'est jamais remplacé. Une page à texte natif très faible sans image est
rendue avec `pdftoppm` avant OCR. Les blocs indiquent leur origine, leur index d'image
éventuel et un possible chevauchement ; les doublons normalisés exacts et les phrases OCR
longues entièrement incluses dans le texte natif sont supprimés. Les coordonnées, confiances par mot, hash de page, timeout et progression
fine restent à compléter dans la Phase 3.

## Configuration et valeurs par défaut

Nemo distingue les valeurs livrées par l'application, les préférences personnelles et les options ponctuelles. Le fichier versionné [`config/defaults.json`](config/defaults.json) centralise les valeurs initiales par domaine. Le crate `nemo-config` le valide au démarrage et conserve une instance immuable partagée en mémoire : le JSON n'est pas reparsé à chaque lecture. Le schéma est disponible dans [`schemas/defaults.schema.json`](schemas/defaults.schema.json), le détail du chargement dans [Defaults applicatifs](docs/DEFAULTS_CONFIGURATION.md) et l’inventaire des valeurs déplacées ou conservées dans [Audit des valeurs par défaut](docs/DEFAULTS_AUDIT.md).

Les préférences réellement choisies par l'utilisateur restent dans `defaults.toml` et `providers.toml`, hors du vault ; `nemo config defaults show|list|set|reset` les consulte et les modifie. `list` affiche les types et contraintes des clés configurables. Les arguments explicites d'une commande ont priorité sur ces préférences. Les secrets restent dans le trousseau système ou dans l'environnement. Le contexte académique (`nemo context show|use|set|clear`) est un état séparé, propre au vault. Voir [defaults et contexte courant](docs/CLI_DEFAULTS_AND_CONTEXT.md).

## Banque de questions

La banque de questions est accessible avec `nemo questions`. Voir [`docs/QUESTIONS.md`](docs/QUESTIONS.md) pour le format JSON d'entrée, la création, la consultation, les révisions immuables et l'archivage.
