# Nemo

Assistant académique local-first, Rust, CLI d'abord. Ce dépôt contient les fondations Phase 0, l'ingestion et la recherche de la Phase 1, ainsi que les premiers incréments de traitements et d'audio de la Phase 2 de la spécification NEMO v1.0 (06/11/2026).

> La spécification complète est conservée dans `docs/specification/`. En cas d'écart, le contrat validé prévaut ; toute modification de contrat doit être explicite et documentée.

## État des incréments

Fondations Phase 0 livrées :

- workspace Rust modulaire ; six crates fondatrices (`domain`, `core`, `store`, `vault`, `app`, `cli`) et `nemo-media` ajouté en Phase 2 ;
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

Non livré et volontairement non simulé : import interactif, recherche dans les contenus extraits, extraction PDF, capture micro, transcription ASR, OCR, digest IA, revue, quiz, web local, sauvegarde/restauration. Ces fonctions restent des incréments ultérieurs du contrat.

## Prérequis

- Linux (Ubuntu 24.04 est la cible initiale ; Fedora est également utilisé pour le développement) ;
- Rust avec `rustfmt` et `clippy` (Edition 2024 ; MSRV déclarée 1.85) ;
- Git ;
- FFmpeg et FFprobe dans `PATH` pour les commandes `nemo audio` ;
- Python 3 facultatif pour certains scripts/outils de développement.

FFmpeg/FFprobe ne sont pas requis pour compiler le workspace, mais sont nécessaires pour inspecter et normaliser les audios. Poppler, Tesseract, Whisper et un runtime LLM ne sont pas encore requis par les fonctionnalités livrées.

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

La commande `retry` remet en file uniquement un job `failed` ou `interrupted`, si sa limite de tentatives n'est pas atteinte. À la migration, un job historique resté `running` devient `interrupted`, car l'ancien schéma ne conservait pas de résultat d'exécution vérifiable. La création et l'exécution des jobs sont exposées aux cas d'usage de `nemo-app` ; elles seront raccordées aux commandes `process`, `transcribe` et `extract` dans les incréments spécialisés. Aucun moteur de traitement n'est exécuté par ce patch.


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

FFmpeg et FFprobe doivent être installés et accessibles dans `PATH`. La présence des deux
outils est contrôlée par `nemo doctor`. Ce patch ne capture pas encore le micro, ne lance
pas Whisper et ne réalise aucun débruitage.
