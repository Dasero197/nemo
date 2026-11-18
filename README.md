# Nemo

Assistant académique local-first, Rust, CLI d'abord. Ce dépôt couvre les fondations des Phases 0 à 2, l'extraction documentaire de la Phase 3 et les premières fonctions de digest/LLM, de taxonomie manuelle et de suggestions IA de topics avec revue humaine en Phase 4, ainsi qu'une banque de questions versionnée avec revue humaine en Phase 5 de la spécification NEMO v1.0 (06/11/2026).

> La spécification complète est conservée dans `docs/specification/`. En cas d'écart, le contrat validé prévaut ; toute modification de contrat doit être explicite et documentée.

## État des incréments

Fondations Phase 0 livrées :

- workspace Rust modulaire ; crates fondatrices (`domain`, `core`, `store`, `vault`, `app`, `cli`) et crates spécialisés `nemo-media`, `nemo-asr`, `nemo-docs`, `nemo-llm` et `nemo-quiz` ;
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
- commandes `doc list`, `doc show`, `doc link` et `doc unlink`.

Incréments Phase 2 livrés après le POC ASR initial : contexte initial et lexique facultatifs pour Whisper (Patch 007), progression observable des traitements FFmpeg/Whisper et sortie NDJSON (Patch 008), puis correction humaine des segments avec révisions approuvées immuables et indexation FTS5 mise à jour (Patch 009).

Consulter la transcription effective (dernière révision approuvée, ou transcript brut si aucune révision n'existe) et l'exporter :

```bash
nemo transcript show <job-ref> <run-ref>
nemo transcript show <job-ref> <run-ref> --format srt --output cours.srt
nemo transcript show <job-ref> <run-ref> --format vtt --output cours.vtt
nemo --json transcript show <job-ref> <run-ref>
```

L'export refuse d'écraser un fichier existant. `--json` produit l'objet complet avec les références de provenance.

Phase 3 (patchs 012, 023 et 024) : extraction PDF par page via Poppler, jobs/runs immuables, artefacts versionnés et indexation FTS5. Avec `--ocr`, Nemo détecte les pages qui contiennent des images intégrées et OCRise ces images séparément ; les pages sans image et avec très peu de texte natif peuvent être rendues puis OCRisées comme dérivation de page. `nemo extract <resource-ref> [--ocr]` conserve les blocs `native` et `ocr` séparément, signale les chevauchements textuels possibles et ne supprime que les doublons normalisés sûrs. L'option reste désactivée par défaut et `--output` n'écrase jamais un fichier existant.

Préparation et génération du digest (patchs 013–018) : `nemo digest prepare <session-ref> [--ocr] [--exclude <ressource>]` assemble les pages PDF, les fichiers texte UTF-8 et les dernières révisions de transcription explicitement approuvées. Chaque chunk conserve sa ressource, sa provenance et sa localisation (page ou intervalle audio). Le paquet JSON v2 inclut les termes de lexique mémorisés par les runs ASR retenus ; les transcriptions brutes non approuvées ne sont jamais envoyées au modèle. Les formats non pris en charge et les exclusions explicites sont signalés. `nemo digest run <session-ref> [--provider <profile-id>] [--model <model-id>] [--packet <packet-ref>]` choisit un profil configuré (Claude, Gemini, OpenAI, API compatible, Ollama ou llama.cpp), appelle son adaptateur, valide localement chaque preuve et conserve un run immuable avec requête, réponse brute, digest et manifeste. Un digest valide reste `needs_review` : il n'est jamais adopté automatiquement.

Revue et adoption (patch 020) : `nemo review <run-ref>` affiche les éléments, leurs preuves et leurs états. `approve <item-id>`, `reject <item-id> [--reason ...]` et `edit <item-id> [--content ...] [--latex ...] [--explanation ...]` créent une nouvelle révision immuable de revue ; toute correction, même après approbation/rejet, repasse obligatoirement en attente. `nemo review <run-ref> adopt` écrit une note Markdown versionnée ne contenant que les éléments approuvés et l'indexe dans FTS5. Le JSON du digest généré n'est jamais modifié, et une réadoption identique est idempotente.

Export PDF pédagogique (patchs 061–066) : `nemo build <session-ref> --format pdf --list-elements` inspecte les catégories approuvées ; `nemo build <session-ref> --format pdf [--profile exam] [--output support.pdf] [--theme academic]` compile un PDF du digest approuvé. Sans `--output`, le nom `nemo-<référence-courte-de-séance>.pdf` est utilisé ; chaque PDF est accompagné de son manifeste `*.pdf.manifest.json` et ni l'un ni l'autre n'est écrasé. Le manifeste JSON trace le digest, la révision, la sélection, la version Typst, les titres/identifiants de ressources ainsi que les empreintes du PDF, du thème/template et des assets. Le compilateur Typst doit être installé séparément et accessible dans `PATH`. `nemo pdf theme init|list|validate` gère les thèmes locaux sous la configuration utilisateur ; `--theme-file` applique un thème TOML au renderer intégré.

Historique Git : `nemo history status`, `nemo history log --limit 20` et `nemo history diff [REF]` consultent le dépôt propre au vault. `nemo history checkpoint [--message "..."]` n'inclut que les métadonnées et documents texte explicitement autorisés (configuration non secrète, prompts/schémas, manifestes, notes Markdown adoptées) ; il exclut la base `.nemo`, les médias et les fichiers binaires. Il affiche les fichiers retenus/exclus et demande confirmation ; en mode non interactif, passe `--yes` après avoir examiné l'aperçu. Les changements déjà indexés bloquent le checkpoint afin qu'ils ne soient pas committés par surprise.

`nemo history sync` actualise le remote upstream configuré, présente la destination et les commits, puis demande confirmation avant le push ; `--yes` confirme explicitement en mode non interactif. `nemo history restore <REF> <CHEMIN> --to <NOUVEAU_FICHIER>` copie un artefact texte autorisé vers une destination hors du vault qui ne doit pas déjà exister. `--json` fournit des objets structurés pour ces commandes Nemo ; l'option reste refusée avec le passthrough `nemo history -- <arguments Git>`, exécuté sans shell depuis la racine du vault. Git doit être installé et le vault doit être la racine de son propre dépôt ; initialise-le au besoin avec `nemo history -- init`.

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
```

Les profils décrivent le protocole et le modèle. Les adaptateurs HTTP natifs (Anthropic, Gemini, OpenAI, compatible OpenAI, Ollama et llama.cpp) sont intégrés et testés via des serveurs HTTP simulés. Une API qui ne respecte aucun protocole pris en charge nécessitera un nouvel adaptateur `LlmProvider`, sans modifier les entités ni le domaine. Les endpoints distants exigent HTTPS ; HTTP n'est accepté que sur loopback pour les runtimes locaux. Le support du trousseau système (Secret Service/keyring) sera branché au résolveur de secrets dédié ; le fallback par variable d'environnement est défini ici.

Non livré et volontairement non simulé : débruitage, benchmark comparatif des modèles sur des extraits réels, intégration `whisper-rs`, sessions de quiz interactives et tentatives persistées, statistiques, web local et sauvegarde/restauration. La banque de questions est versionnée (patch 037), son CLI CRUD est disponible (patch 039), ses versions se valident via le moteur générique `nemo iter` (patch 041) et le moteur métier pur de sélection/correction déterministes est introduit dans `nemo-quiz` (patch 042). Le branchement SQLite/application, le parcours CLI et les agrégats d'historique restent à livrer. Les suggestions IA de topics sont livrées dans le patch 032 ; leur revue humaine est intégrée au moteur générique `nemo iter` livré dans le patch 033. La taxonomie manuelle, les alias, relations et associations de topics sont livrés ; la Phase 2 reste ouverte tant que les essais matériels de capture, les mesures ASR et l'évaluation audio prévues par la spécification ne sont pas terminés.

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

FFmpeg/FFprobe et `whisper-cli` ne sont pas requis pour compiler le workspace. Ils sont nécessaires à l'inspection/normalisation et à la transcription locale. Poppler, Tesseract et un runtime LLM restent hors du périmètre livré.

## Démarrage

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
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" doc list --course <course-ref>

# Extraction PDF par page ; l'OCR reste explicite et facultatif
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" extract <resource-ref>
cargo run -p nemo-cli -- --vault "$HOME/Documents/NemoVault" extract <resource-ref> --ocr --output extraction.txt
cargo run -p nemo-cli -- --json --vault "$HOME/Documents/NemoVault" extract <resource-ref> --ocr --output extraction.json
```

`NEMO_VAULT` peut remplacer `--vault`. Sans ces deux options, Nemo utilise le répertoire de données utilisateur renvoyé par `directories`.

### Sortie JSON

Ajoute `--json` pour les intégrations shell :

```bash
nemo --vault "$HOME/Documents/NemoVault" --json year list
nemo --json --vault "$HOME/Documents/NemoVault" today
```

## Structure

```text
.
├── crates/
│   ├── nemo-domain/    # entités et invariants métier ; aucune dépendance infrastructure
│   ├── nemo-core/      # ports / contrats applicatifs
│   ├── nemo-store/     # SQLite, migrations, repositories
│   ├── nemo-vault/     # chemins, TOML, fichiers, empreintes
│   ├── nemo-media/     # adaptateurs média locaux FFmpeg/FFprobe
│   ├── nemo-asr/       # adaptateur ASR externe whisper-cli
│   ├── nemo-docs/      # extraction PDF native et OCR conditionnel
│   ├── nemo-llm/       # port LLM, contrats structurés et validation des preuves
│   ├── nemo-quiz/      # sélection déterministe, plans et correction QCM
│   ├── nemo-app/       # cas d'usage et orchestration
│   └── nemo-cli/       # binaire `nemo`
├── schemas/            # JSON Schema versionnés
├── docs/               # architecture, contrat, protocole de patch
├── scripts/            # contrôles exécutables localement
└── .github/workflows/  # CI
```

## Flux de contribution par patch

Le dépôt livré n'est pas encore un dépôt Git initialisé. Après extraction :

```bash
git init
git add .
git commit -m "chore: bootstrap Nemo Phase 0 workspace"
git branch -M main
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

## Données et confidentialité

Le vault sépare les sources et artefacts versionnables de sa base active : `.nemo/state.sqlite3` est exclu de Git. Les profils fournisseurs sont conservés dans la configuration utilisateur, séparément du vault. Seuls les noms de variables d'environnement sont persistés pour référencer les secrets ; la valeur de la clé API ne doit jamais être placée dans un TOML, une commande ou le vault. Le résolveur par environnement est fourni dans cet incrément ; le branchement du trousseau système (Secret Service/keyring) et les adaptateurs réseau sont les incréments suivants. Les originaux ne doivent pas être altérés par les futurs pipelines.

## Licence du projet

La licence de distribution de Nemo n'est pas définie par le cahier des charges. Aucun octroi de licence n'est présumé dans ce socle ; choisir explicitement une licence avant publication ou redistribution.


## Audio local (Phase 2 — incréments 010-A à 010-C)

Lister les sources d'entrée visibles par le système :

```bash
nemo audio devices
nemo --json audio devices

# Capture interactive liée à une séance explicite
nemo ingest record --session <session-ref> [--source professor_lecture]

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

La commande `retry` remet en file uniquement un job `failed` ou `interrupted`, si sa limite de tentatives n'est pas atteinte. À la migration, un job historique resté `running` devient `interrupted`, car l'ancien schéma ne conservait pas de résultat d'exécution vérifiable. La création et l'exécution des jobs sont exposées aux cas d'usage de `nemo-app` ; les traitements audio de normalisation et de transcription les utilisent désormais. L'extraction documentaire et le pipeline `process` complet restent à venir.


## Audio local — fondation Phase 2 (Patch 005)

Les ressources audio importées peuvent être inspectées avec FFprobe, puis préparées pour
un futur moteur ASR avec FFmpeg. La normalisation écrit un nouveau WAV PCM signé 16 kHz
mono dans le vault ; le fichier source et sa copie originale restent intacts. Chaque
normalisation crée un job/run auditable et un manifeste de dérivation.

```bash
nemo audio inspect <resource-ref>
nemo audio normalize <resource-ref>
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

Le téléchargement des poids n'est jamais automatique lors de `nemo init`, `doctor`, de la compilation ou d'une commande `transcribe`. Pour transcrire, indique un modèle :

```bash
nemo transcribe <audio-ref> --model "$HOME/.cache/nemo/models/whisper/ggml-small-q5_1.bin" --language auto --threads 4
```

`NEMO_WHISPER_MODEL` peut remplacer `--model`. Les langues acceptées sont `auto` ou un code ISO de deux/trois lettres. L'option de threads est réglable ; sa valeur par défaut n'est pas un résultat de benchmark. `nemo doctor` vérifie la présence de `whisper-cli`.

Le Patch 006 valide l'intégration logicielle et la traçabilité, mais ne fixe pas encore de modèle par défaut ni de promesse de vitesse. Il reste à mesurer `base` et `small-q5_1` sur plusieurs extraits représentatifs de cours (français clair, vocabulaire technique, bruit de salle), à comparer la qualité avec une référence corrigée et à relever le RTF et la mémoire sur la machine cible. Whisper.cpp est épinglé au tag officiel `v1.9.5` ; les poids de modèle sont des fichiers distincts dont les conditions d'utilisation doivent être vérifiées indépendamment.

### Digest IA

```bash
nemo digest prepare <session-ref>
nemo digest run <session-ref> [--provider <profile-id>] [--model <model-id>] [--packet <packet-ref>]
```

La génération utilise un profil fournisseur configuré (`nemo config providers`) et crée un run immuable qui reste à valider humainement.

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

## Defaults et contexte courant

Nemo sépare le choix des outils de la sélection du travail académique. `nemo config defaults show|set|reset` affiche et configure les références par défaut (fournisseur/modèle digest, modèle et options Whisper, OCR). `nemo context show|clear` affiche ou efface le contexte du vault. `nemo use <ref>` sélectionne un cours ou une séance ; les commandes qui acceptent le contexte peuvent alors omettre leur référence. Les opérations réussies avec une cible explicite mettent à jour le contexte après succès ; les résolutions implicites ne le modifient pas. Les defaults configurent également la température, le plafond de tokens et le timeout des digests. Une option unique est sélectionnée automatiquement, tandis que plusieurs options sans default explicite provoquent une erreur d'ambiguïté plutôt qu'un choix arbitraire. Voir [docs/CLI_DEFAULTS_AND_CONTEXT.md](docs/CLI_DEFAULTS_AND_CONTEXT.md).

## Banque de questions

La banque de questions est accessible avec `nemo questions`. Voir [`docs/QUESTIONS.md`](docs/QUESTIONS.md) pour le format JSON d'entrée, la création, la consultation, les révisions immuables et l'archivage.
