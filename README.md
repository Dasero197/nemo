# Nemo

Assistant académique local-first, Rust, CLI d'abord. Ce dépôt contient les fondations Phase 0, l'ingestion et la recherche de la Phase 1, ainsi que les fondations audio et la première transcription locale de la Phase 2 de la spécification NEMO v1.0 (06/11/2026).

> La spécification complète est conservée dans `docs/specification/`. En cas d'écart, le contrat validé prévaut ; toute modification de contrat doit être explicite et documentée.

## État des incréments

Fondations Phase 0 livrées :

- workspace Rust modulaire ; six crates fondatrices (`domain`, `core`, `store`, `vault`, `app`, `cli`) et adaptateurs spécialisés `nemo-media` et `nemo-asr` ajoutés en Phase 2 ;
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

Non livré et volontairement non simulé : extraction PDF/OCR, débruitage, benchmark comparatif des modèles sur des extraits réels, intégration `whisper-rs`, digest IA, revue, quiz, web local et sauvegarde/restauration. La Phase 2 reste ouverte tant que les essais matériels de capture, les mesures ASR et l'évaluation audio prévues par la spécification ne sont pas terminés.

## Prérequis

- Linux (Ubuntu 24.04 est la cible initiale ; Fedora est également utilisé pour le développement) ;
- Rust avec `rustfmt` et `clippy` (Edition 2024 ; MSRV déclarée 1.85) ;
- Git ;
- FFmpeg et FFprobe dans `PATH` pour les commandes `nemo audio` et `nemo transcribe` ;
- `alsa-lib-devel` et `pkgconf-pkg-config` sur Fedora, ou `libasound2-dev` et `pkg-config` sur Ubuntu, pour compiler le backend CPAL ALSA ;
- `whisper-cli` dans `PATH` et un modèle GGML téléchargé explicitement pour `nemo transcribe` ;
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

Le vault sépare les sources et artefacts versionnables de sa base active : `.nemo/state.sqlite3` est exclu de Git. Les secrets fournisseurs ne sont pas pris en charge dans cette phase et ne doivent jamais être placés dans `nemo-vault.toml`. Les originaux ne doivent pas être altérés par les futurs pipelines.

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
