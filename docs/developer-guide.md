# Guide du développeur — Nemo

Bienvenue ! Ce guide t'aide à configurer ton environnement et à contribuer efficacement au projet.

## Sommaire

1. [Prérequis de développement](#1-prérequis-de-développement)
2. [Cloner et compiler](#2-cloner-et-compiler)
3. [Architecture du workspace](#3-architecture-du-workspace)
4. [Flux de développement](#4-flux-de-développement)
5. [Tests](#5-tests)
6. [CI locale](#6-ci-locale)
7. [Commits et branches](#7-commits-et-branches)
8. [Soumettre une PR](#8-soumettre-une-pr)
9. [Règles de code Rust](#9-règles-de-code-rust)
10. [Ajouter une commande CLI](#10-ajouter-une-commande-cli)
11. [Schémas et defaults](#11-schémas-et-defaults)

---

## 1. Prérequis de développement

| Outil | Rôle | Installation / remarque |
|-------|------|-------------------------|
| Rust | Toolchain du workspace | Stable (voir `rust-toolchain.toml`), via [rustup.rs](https://rustup.rs) |
| cargo | Build, tests et packaging | Inclus avec Rust |
| ALSA (Linux) | En-têtes requis pour compiler la capture audio CPAL | Paquet de développement de la distribution (par ex. `libasound2-dev` sur Debian/Ubuntu ou `alsa-lib-devel` sur Fedora) |
| FFmpeg / FFprobe | Runtime audio | Après compilation, `cargo run --bin nemo -- deps install --needed` ou `nemo deps install --needed` |
| Poppler | Extraction PDF | Même commande `nemo deps install --needed` |
| Worker faster-whisper ou `whisper-cli` et modèle ASR local | Tests réels ASR | Voir [`asr.md`](./asr.md) ; le worker faster-whisper est fourni manuellement, les modèles se téléchargent avec `nemo config asr model download` |
| Tesseract / Typst / runtimes LLM locaux | Fonctionnalités optionnelles | `nemo deps install --all` |
| Git, CMake, Make et compilateur C++ | Construction de whisper.cpp | Prérequis conditionnels décrits par `nemo-deps` ; Windows utilise les composants C++ x64 de Visual Studio Build Tools, pas GNU Make |

Les dépendances externes de runtime sont décrites dans [`dependencies.md`](./dependencies.md). Le guide [`asr.md`](./asr.md) distingue l'état des moteurs, des modèles et des profils techniques, y compris les composants qui ne sont pas encore publiés comme bundles automatisables.
Une fois le binaire compilé, utilise `nemo doctor` (ou `cargo run --bin nemo -- doctor`)
pour inspecter l'environnement, puis `nemo deps install --needed` pour préparer
les outils requis. Les tests d'installation réelle doivent être réalisés sur
les plateformes cibles ; les en-têtes ALSA restent un prérequis de compilation
spécifique à Linux.

**Outils Rust recommandés :**

```bash
rustup component add rustfmt clippy
cargo install cargo-nextest  # runner de tests plus rapide (optionnel)
```

---

## 2. Cloner et compiler

```bash
git clone https://github.com/Dasero197/nemo.git
cd nemo

# Vérifier que tout compile
cargo check --workspace --all-targets --all-features

# Compiler en mode debug
cargo build --workspace

# Compiler le CLI en mode release
cargo build --release --bin nemo

# Lancer le CLI depuis la source
cargo run --bin nemo -- --help

# Explorer l'arbre complet des commandes (utile pour les devs et agents IA)
cargo run --bin nemo -- discover
cargo run --bin nemo -- discover --json
```

### Développer Nemo avec le worker faster-whisper depuis son dépôt séparé

Le worker reste un projet indépendant. Pour lancer Nemo depuis ce checkout en
utilisant directement le code du worker (sans créer une release ou copier un
bundle), prépare son environnement une première fois puis lance :

```bash
./scripts/start-from-source.sh \
  --worker-source ../nemo-faster-whisper-worker \
  --setup-worker \
  -- doctor

# Aux lancements suivants, si l'environnement .venv existe déjà :
./scripts/start-from-source.sh \
  --worker-source ../nemo-faster-whisper-worker \
  -- transcribe <material-ref>
```

Le script valide `--version`, `--capabilities --json` et `--diagnostics --json`,
puis définit `NEMO_FASTER_WHISPER_WORKER_BIN` uniquement pour le processus Nemo
qu'il lance. Le projet worker est installé en mode éditable dans son `.venv` par
`uv sync`, donc les modifications Python du checkout sont visibles dès le
lancement suivant de Nemo. Une modification des dépendances ou du lockfile exige
à nouveau `--setup-worker`. Le script PowerShell équivalent est
`scripts/start-from-source.ps1`.

Pour installer Nemo en release depuis les sources tout en reliant un checkout
worker à l'installation utilisateur :

```bash
./scripts/install-from-source.sh \
  --worker-source ../nemo-faster-whisper-worker \
  --setup-worker
```

Cette option installe un petit launcher géré dans `~/.local/bin` qui délègue au
point d'entrée de la `.venv` du worker. Le code Python reste dans son dépôt et
n'est pas copié dans Nemo. L'installation refuse d'écraser un exécutable worker
existant qui n'a pas été créé par ce mécanisme. Pour supprimer le lien de
développement, supprime uniquement le fichier géré
`~/.local/bin/nemo-faster-whisper-worker` après avoir vérifié son marqueur.

Ce launcher global est une commodité de développement : il ne démarre aucun
serveur ni service réseau. En production, Nemo privilégie son runtime privé et
versionné ; le launcher utilisateur n'est utilisé qu'en absence de ce runtime.

---

## 3. Architecture du workspace

Nemo est organisé en **workspace Cargo multi-crates** avec une architecture hexagonale (ports & adaptateurs) :

```
nemo/
├── crates/
│   ├── nemo-domain/      # Entités métier pures — aucune dépendance infrastructure
│   ├── nemo-core/        # Ports, contrats applicatifs et présentation
│   ├── nemo-store/       # Adaptateur SQLite et repositories par domaine
│   ├── nemo-vault/       # Gestion sûre du système de fichiers du vault
│   ├── nemo-config/      # Configuration, defaults et validation
│   ├── nemo-deps/        # Catalogue déclaratif et résolution des dépendances externes
│   ├── nemo-app/         # Orchestration des cas d'usage
│   ├── nemo-cli/         # Interface CLI (Clap, dispatch, handlers, output)
│   ├── nemo-media/       # Inspection et normalisation des médias
│   ├── nemo-asr/         # Adaptateurs ASR faster-whisper / whisper.cpp et catalogue de modèles
│   ├── nemo-docs/        # Extraction PDF / OCR
│   ├── nemo-ai/          # Moteur IA : providers, routage, quotas, exécution, checkpoints, usage
│   ├── nemo-export/      # Sélection documentaire, thèmes et rendu Typst/PDF
│   ├── nemo-web/         # Serveur local de quiz et réception de fichiers
│   └── nemo-quiz/        # Logique quiz pure
├── config/defaults.json  # Valeurs par défaut centralisées
├── schemas/              # Schémas JSON (defaults, digest, vault…)
├── prompts/              # Prompts LLM versionnés (inclus à la compilation par nemo-app)
├── templates/            # Templates Typst
├── docs/                 # Documentation
├── scripts/              # Scripts utilitaires
└── .github/workflows/    # CI GitHub Actions
```

Nemo utilise `nemo-deps` pour décrire les outils externes ; leur installation
et leur diagnostic ne doivent pas être recopiés dans des listes propres à chaque
commande.

### Règles d'architecture fondamentales

1. **`nemo-domain` est pur** : zéro dépendance vers adaptateurs, SQLite, CLI, async ou LLM.
2. **Les cas d'usage de `nemo-app` consomment des ports (traits) déclarés dans `nemo-core`**, jamais des adaptateurs.
3. **Les adaptateurs** (store, media, asr, docs…) **implémentent les ports** de `nemo-core`.
4. **Le CLI** (`nemo-cli`) **ne contient pas de logique métier** — il délègue à `nemo-app`.
5. **Toute IA passe par `nemo-ai`** : ce crate autonome ne dépend, côté Nemo, que de `nemo-config` et `nemo-vault`. Hors de `nemo-ai`, le code de production n'appelle jamais `.generate_structured(` ni `AiOperationStore` ; il exécute une stratégie via `AiRoute::execute`. `scripts/check-nemo-ai-architecture.sh` (tâche `ai-architecture` de `verify.sh`) le vérifie.

---

## 4. Flux de développement

```
Issue → branche feature/xxx → commits atomiques → PR → revue → merge
```

**Avant de commencer :**

1. Ouvre (ou trouve) une Issue décrivant le problème/fonctionnalité.
2. Crée une branche depuis `main` : `git checkout -b feat/ma-fonctionnalite`.
3. Un patch = un objectif métier précis. Ne mélange pas refactorisation et fonctionnalité.

---

## 5. Tests

```bash
# Lancer tous les tests
cargo test --workspace --all-features

# Avec cargo-nextest (plus rapide, meilleur affichage)
cargo nextest run --workspace --all-features

# Tests d'un crate spécifique
cargo test -p nemo-store

# Tests avec logs visibles
RUST_LOG=debug cargo test --workspace -- --nocapture
```

**Règles de test :**

- Tout nouveau comportement doit avoir un test.
- Tout changement de schéma SQLite doit ajouter une **migration incrémentale** et un test de migration.
- Ne jamais utiliser de données réelles (cours, transcriptions, secrets) dans les fixtures.
- Les tests d'intégration vont dans `crates/<crate>/tests/`.

---

## 6. CI locale

Le script de vérification accepte plusieurs tâches, ce qui permet de choisir
un contrôle ciblé ou un lot complet :

```bash
# Tâches disponibles
./scripts/verify.sh --list

# Les mêmes contrôles de qualité que le job dédié de la CI
./scripts/verify.sh quality

# Contrats, tests et contrôle des licences
# (`contracts` inclut le contrôle d'architecture `ai-architecture`)
./scripts/verify.sh contracts test licenses

# Seulement l'autonomie et les frontières de nemo-ai
./scripts/verify.sh ai-architecture

# Tout vérifier localement, prérequis compris
./scripts/verify.sh all

# Préflight complet avant une release GitHub (formate, teste et construit)
./scripts/prepare-release.sh

# Exiger aussi un dépôt propre à la fin du préflight
./scripts/prepare-release.sh --require-clean

# Noms réservés, uniquement si les crates doivent être publiées sur crates.io
./scripts/verify.sh crate-names
```

> Si l'une de ces commandes échoue, corrige le problème localement avant de pousser.
> `prepare-release.sh` exécute également les tests des installateurs/désinstallateurs,
> le build `--release --locked` et un essai de packaging local. Les runners macOS
> et Windows restent à valider sur GitHub Actions.
> Pour installer l'outil de contrôle des licences : `cargo install cargo-deny --locked --version 0.22.0`.

---

## 7. Commits et branches

**Format de commit :** `type(scope): description`

| Type | Usage |
|------|-------|
| `feat` | Nouvelle fonctionnalité |
| `fix` | Correction de bug |
| `refactor` | Refactorisation sans changement de comportement |
| `test` | Ajout / modification de tests uniquement |
| `docs` | Documentation uniquement |
| `build` | Build system, Cargo.toml |
| `ci` | Workflows CI/CD |
| `chore` | Tâches diverses (gitignore, scripts…) |
| `perf` | Optimisation de performance |
| `security` | Correction de sécurité |

**Exemples :**
```
feat(domain): add immutable material identity
fix(store): enforce unique session-material links
test(quiz): cover multi-select scoring
docs(architecture): clarify digest provider boundary
ci: add Windows cross-compilation target
```

---

## 8. Soumettre une PR

1. Vérifie que la CI locale passe intégralement.
2. Ouvre une PR sur `main` avec :
   - Description du problème résolu
   - Référence à l'Issue concernée (`Closes #N`)
   - Tests exécutés et leur résultat
   - Limitations connues ou points non résolus
3. Attends la revue. Les commentaires de code sont normaux et bienveillants.
4. Ne force-push pas sur une branche en cours de revue.

---

## 9. Règles de code Rust

- **Pas de `unsafe`** sauf décision d'architecture documentée et validée.
- **Pas de `unwrap()`, `expect()`, `todo!()`, `dbg!()`** dans le code produit.
- **Pas de `panic!` comme contrôle de flux** : toutes les erreurs utilisateur doivent être `Result`.
- **Erreurs typées** avec `thiserror` dans les bibliothèques, `anyhow` à la frontière CLI.
- **API publiques documentées** avec `///`. Utilise `#[must_use]` si le résultat ne doit pas être ignoré.
- **Évite les clones inutiles**, les états globaux et les abstractions prématurées.
- **Zéro dépendance prématurée** : justifie licence, maintenance, support Linux, taille de compilation avant tout ajout.

---

## 10. Ajouter une commande CLI

1. Ajoute la variante racine dans `crates/nemo-cli/src/cli/commands.rs` uniquement si une nouvelle commande de premier niveau est nécessaire. Place les arguments et sous-commandes dans `crates/nemo-cli/src/cli/commands/<domaine>.rs` ; réexporte les types nécessaires via la façade `commands.rs`.
2. Définis ou réutilise un port dans `crates/nemo-core/src/ports.rs` si nécessaire ; les contrats doivent rester indépendants de Clap et du terminal.
3. Implémente le cas d'usage dans `crates/nemo-app/src/` et ajoute les tests applicatifs correspondants.
4. Relie la commande dans `crates/nemo-cli/src/cli/dispatch/<domaine>.rs`. Pour une opération de configuration, place l'implémentation dans `crates/nemo-cli/src/cli/configuration/<responsabilité>.rs`. Garde le rendu dans `handlers/` ou `cli::output`, et les interactions dans le module dédié.
5. Préserve les comportements `--json`, `--no-interactive`, les erreurs, la progression et les règles de contexte/defaults. N'ajoute pas de traitement métier dans le dispatcher.
6. Ajoute les tests de parsing Clap, de dispatch et de comportement applicatif dans le crate concerné.
7. Vérifie `nemo discover` : l'arbre est construit depuis les définitions Clap, pas depuis une liste manuelle.
8. Mets à jour `docs/cli-reference.md` et les guides concernés.

### Ajouter ou modifier une opération IA

Une opération IA (digest, questions sources, enrichissement, brouillons de
questions, suggestions de topics…) se compose de deux parties :

1. **Le contrat métier** dans `crates/nemo-app/src/ai_contracts/` : prompt
   versionné (`prompts/`), schéma JSON (`schemas/`) et validation de la
   réponse. Changer la sémantique d'un prompt ou d'un schéma impose une
   nouvelle version : la version sémantique de l'opération fait partie de
   l'empreinte des entrées, sinon un ancien résultat serait réutilisé.
2. **La stratégie** dans `crates/nemo-app/src/service/<nom>_strategy.rs` :
   unités de travail, requêtes One-Shot/Map/Reduce, validation des preuves et
   assemblage. Elle est exécutée par `AiRoute::execute` ; le moteur décide du
   mode, des budgets, des quotas, des retries, des fallbacks et des checkpoints.

La commande métier qui lance l'opération respecte la règle de relance du moteur :
résultat réutilisé sur entrées identiques, reprise depuis les checkpoints si
l'opération est incomplète, nouvelle opération seulement avec `--recompute`.
Le cas d'usage ne doit pas repersister un résultat réutilisé. Ajoute les tests
de stratégie et de reprise, puis lance `./scripts/verify.sh ai-architecture`.
Voir [Moteur IA `nemo-ai`](./nemo-ai-engine.md).

---

### Ajouter ou modifier une dépendance externe

Le catalogue canonique se trouve dans `crates/nemo-deps/src/lib.rs` (`DEPENDENCY_CATALOG`).
Une modification de dépendance doit mettre à jour, selon le cas :

1. `DependencyId` et son tableau exhaustif `DependencyId::ALL` ;
2. `DependencySpec` : fonctionnalité, importance, stratégie de vérification et arguments ;
3. les candidats par plateforme, leur capacité et leurs prérequis ;
4. les tests de catalogue, de plateforme, d'unicité et de cohérence du graphe ;
5. `docs/dependencies.md` et les guides utilisateur lorsque le comportement visible change.

Les niveaux `Required` et `Optional` définissent les dépendances racines de
Doctor. `Conditional` décrit un prérequis (outil de build, téléchargeur ou
gestionnaire) qui n'est contrôlé que s'il est atteignable depuis un candidat de
résolution pertinent sur la plateforme courante. Ne crée pas de liste parallèle
dans `nemo-cli`, `nemo-app` ou un guide utilisateur.

Les stratégies `VerificationProbe` sont interprétées à la frontière CLI dans
`crates/nemo-cli/src/cli/dependency_commands.rs`. Toute nouvelle variante doit
être prise en charge dans les chemins de diagnostic et d'installation ; les
matches exhaustifs doivent faire échouer la compilation tant que le traitement
n'est pas complet. Un contrôle de Doctor doit être en lecture seule, borné,
adapté à la plateforme et ne jamais télécharger ou installer une ressource.

Vérifications minimales après une modification du catalogue :

```bash
cargo test -p nemo-deps
cargo test -p nemo-cli
cargo clippy -p nemo-deps --all-targets -- -D warnings
NEMO_SKIP_FORMAT=1 ./scripts/verify.sh
```

Ces tests automatisés ne remplacent pas les parcours d'acceptation sur des
machines natives propres, avec les gestionnaires et outils réellement pris en
charge.

## 11. Schémas et defaults

Toute valeur configurable doit être :

1. Ajoutée à `config/defaults.json`
2. Ajoutée au DTO/validateur dans `nemo-config`
3. Ajoutée à `schemas/defaults.schema.json`

**Ne jamais** créer une valeur par défaut concurrente dans un crate.

Les constantes de sécurité (tailles maximales, timeouts, limites de payload) restent des **constantes de code** — jamais dans `defaults.json`.

---

## Ressources

- [Architecture détaillée](./architecture.md)
- [Moteur IA `nemo-ai`](./nemo-ai-engine.md)
- [Référence CLI](./cli-reference.md)
- [Checklist de publication open source](./open-source-release-checklist.md)
- [Spécification fonctionnelle](./specification/nemo-specification-implementation-v1.0.md)
- [CONTRIBUTING.md](../CONTRIBUTING.md)
