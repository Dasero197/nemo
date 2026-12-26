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
| Rust | Toolchain du workspace | Version épinglée dans `rust-toolchain.toml`, installée automatiquement par [rustup](https://rustup.rs) ; Dependabot propose chaque nouvelle stable |
| cargo | Build, tests et packaging | Inclus avec Rust |
| ALSA (Linux) | En-têtes requis pour compiler la capture audio CPAL | Paquet de développement de la distribution (par ex. `libasound2-dev` sur Debian/Ubuntu ou `alsa-lib-devel` sur Fedora) |
| FFmpeg / FFprobe | Runtime audio | Après compilation, `cargo run --bin nemo -- deps tools install --needed` ou `nemo deps tools install --needed` |
| Poppler | Extraction PDF | Même commande `nemo deps tools install --needed` |
| Worker faster-whisper ou `whisper-cli` et modèle ASR local | Tests réels ASR | Voir [`asr.md`](./asr.md) ; le worker faster-whisper s'installe avec `nemo deps tools install`, les modèles se téléchargent avec `nemo deps asr-models download` |
| Tesseract / Typst / runtimes LLM locaux | Fonctionnalités optionnelles | `nemo deps tools install tesseract typst` pour les deux premiers ; `nemo deps tools install --all` pour tout l'optionnel |
| Git, CMake, Make et compilateur C++ | Construction de whisper.cpp | Prérequis conditionnels décrits par `nemo-deps` ; Windows utilise les composants C++ x64 de Visual Studio Build Tools, pas GNU Make |

Les dépendances externes de runtime sont décrites dans [`dependencies.md`](./dependencies.md). Le guide [`asr.md`](./asr.md) distingue l'état des moteurs, des modèles et des profils techniques, y compris les composants qui ne sont pas encore publiés comme bundles automatisables.
Une fois le binaire compilé, utilise `nemo doctor` (ou `cargo run --bin nemo -- doctor`)
pour inspecter l'environnement, puis `nemo deps tools install --needed` pour préparer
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
│   ├── nemo-search/      # Recherche tolérante, classement contextuel, pagination (primitive)
│   ├── nemo-shutdown/    # Arrêt propre : protections, activités, Ctrl+C, signaux (primitive)
│   ├── nemo-notify/      # Notifications hors focus : politique, OSC, focus reporting (primitive)
│   ├── nemo-redact/      # Masquage des secrets, partagé par nemo-core et nemo-ai (primitive)
│   ├── nemo-export/      # Sélection documentaire, thèmes et rendu Typst/PDF
│   ├── nemo-fs/          # Écritures atomiques, verrous et dossiers de travail (primitive)
│   ├── nemo-onboarding/  # Pages du guide, étapes de configuration guidée, état de reprise (aucune dépendance Nemo)
│   ├── nemo-package/     # Format d'échange `.nemo-pack` (primitive)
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
5. **Toute IA passe par `nemo-ai`** : ce crate autonome ne dépend, côté Nemo, que des primitives `nemo-config`, `nemo-fs`, `nemo-redact` et `nemo-vault`. Hors de `nemo-ai`, le code de production n'appelle jamais `.generate_structured(` ni `AiOperationStore` ; il exécute une stratégie via `AiRoute::execute`. `scripts/check-nemo-ai-architecture.sh` (tâche `ai-architecture` de `verify.sh`) le vérifie.
6. **Aucune dépendance vers un niveau supérieur** : primitives, modèle métier, ports et moteurs, adaptateurs d'entrée (voir `docs/architecture.md`). Une primitive ne dépend que de primitives. `scripts/check-crate-levels.sh` (tâche `contracts` de `verify.sh`) le vérifie ; une nouvelle crate doit y être rangée.

---

## 4. Flux de développement

```
Issue → branche feature/xxx → commits atomiques → PR → revue → merge
```

**Avant de commencer :**

1. Ouvre (ou trouve) une Issue décrivant le problème/fonctionnalité.
2. Crée une branche depuis `develop` : `git checkout develop && git checkout -b feature/ma-fonctionnalite` (ou `fix/…` pour un correctif).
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
- **Aucun test ne touche l'environnement de l'utilisateur.** Configuration
  (`~/.config/nemo`), données (`~/.local/share/nemo`, dont les quotas IA
  `ai/runtime.sqlite3` et l'usage `ai/usage.sqlite3`), cache (`~/.cache/nemo`) et
  outils système (gestionnaires de paquets, trousseau) restent hors d'atteinte.
  Un test crée ses dossiers dans un répertoire temporaire, s'en sert, puis le
  détruit ; il injecte ses dépendances (`AiEngine::from_parts`, diagnostic
  système vide pour `setup`…) au lieu d'appeler les constructeurs « utilisateur ».
  - Les clés d'API passent par le port `SecretStore` de `nemo-ai` : un test donne
    un `MemorySecretStore` (feature `test-support` hors de `nemo-ai`), qui peut
    simuler un trousseau en panne, et ne touche jamais le trousseau réel.
  - Dans `nemo-app`, pendant les tests du crate, configuration et cache sont
    redirigés vers un dossier voisin du vault du test (`<vault>.test-user`).
  - Un binaire lancé par un test e2e reçoit `HOME` et les `XDG_*` d'un dossier
    temporaire, ainsi que `NEMO_NO_NOTIFY=1`.
  - `scripts/verify.sh test` lance la suite avec un `HOME` vide et jetable, et
    échoue si un test y écrit quoi que ce soit (seul le cache `ccache` de la
    compilation est toléré).

---

## 6. CI locale

Le script de vérification accepte plusieurs tâches, ce qui permet de choisir
un contrôle ciblé ou un lot complet :

```bash
# Tâches disponibles
./scripts/verify.sh --list

# Les contrôles de qualité de la CI en local, sans les avis RustSec
./scripts/verify.sh quality

# Avis RustSec (Internet requis) et version minimale de Rust (chaîne Rust
# minimale requise) : ni `quality`, ni `all`, ni `prepare-release.sh` ne les
# lancent ; la CI les vérifie (`quality advisories` et le job `msrv`)
./scripts/verify.sh advisories msrv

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
> et Windows restent à valider sur GitHub Actions : le job `platform` y lance Clippy
> (`-D warnings`) puis les tests sur chaque système. Le comportement à l'exécution du
> code propre à Windows et à macOS (verrous et renommages de `nemo-fs`, signaux de
> `nemo-shutdown`, trousseaux, notifications, `uninstall.ps1`) ne se vérifie pas depuis
> Linux : il reste une vérification manuelle, confirmée par les retours des utilisateurs.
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

### Branches et chemin vers une release

```text
feature/… ──PR──▶ develop ──PR (CI + répétition de release vertes)──▶ main ──git push origin vX.Y.Z──▶ release
```

| Branche | Rôle | Ce que GitHub Actions y exécute |
| --- | --- | --- |
| `feature/…`, `fix/…` | Une fonctionnalité ou un correctif, partant de `develop` | `Rust CI` (qualité, tests Linux, Windows et macOS ARM) sur la PR vers `develop` |
| `develop` | Intégration : tout ce qui est terminé | `Rust CI` à chaque push, seul run qui enregistre le cache Cargo ; `Release binaries` en répétition quand l'empaquetage change (workflow, installateurs, `config/defaults.json`, polices) |
| `main` | Ce qui est publié ou prêt à l'être | Sur la PR vers `main` : `Rust CI` sur les 4 plateformes (macOS Intel compris) et la répétition de release. Rien au push : `main` ne reçoit que des PR déjà testées |

- **Répétition de release** : build release des 4 plateformes, sans cache comme
  la release, archives extraites et testées (`nemo --version` à la bonne
  version, `nemo discover`), SHA-256 vérifiés, rien n'est publié. L'archive
  macOS x86_64 est compilée sur le runner ARM puis testée sur un Mac Intel. Les archives restent téléchargeables trois jours
  (artefact `release-assets`). Elle se lance aussi à la main (`workflow_dispatch`).
- **`develop → main`** : fusionner avec un **commit de fusion**, jamais en squash
  (un squash fait diverger les deux branches et crée des conflits à la PR
  suivante). Les PR `feature → develop` peuvent être squashées.
- **Release** : depuis `main`, `git tag v<version> && git push origin v<version>`.
  Le workflow vérifie que le tag égale la version du workspace et que les notes
  et le changelog existent, reconstruit sans cache, crée la release en brouillon
  avec tous ses fichiers, puis la publie. Si une étape échoue, rien n'est
  visible : corriger, supprimer le tag (`git push --delete origin v<version>`)
  et le recréer. Le texte de la release est `docs/releases/v<version>.md`
  (son titre `#` est remplacé par « Nemo v<version> », ses liens relatifs
  pointent vers le tag).
- **Correctif urgent** : `fix/…` depuis `main`, PR vers `main`, puis fusion de
  `main` dans `develop`.

## 8. Soumettre une PR

1. Vérifie que la CI locale passe intégralement.
2. Ouvre une PR sur `develop` (jamais directement sur `main`) avec :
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
- **Protège les écritures en plusieurs étapes contre l'arrêt** (voir ci-dessous).

### Arrêt propre : protéger son code

`nemo-shutdown` intercepte Ctrl+C, SIGTERM et la fermeture du terminal. N'importe quel
code peut s'en servir, sans rien recevoir en paramètre :

```rust
// Écriture courte en plusieurs étapes : l'arrêt attend la fin (au plus 30 s).
let _guard = nemo_shutdown::protect("import de la ressource");

// Même chose en bloc, synchrone ou async.
nemo_shutdown::protected("commit", || commit())?;
nemo_shutdown::protected_async("sauvegarde", async { save().await }).await?;

// Travail long et annulable : Ctrl+C demande confirmation, puis le jeton passe à vrai.
let _activity = nemo_shutdown::activity("Transcription");
let _subscription = nemo_shutdown::token().on_request(move || cancellation.cancel());
```

- Une **protection** (`protect`) est une garde : la protection dure jusqu'à la fin du
  bloc, y compris sur `?` ou un panic. Écris `let _guard = …` : `let _ = …` la détruit
  immédiatement (le compilateur avertit grâce à `#[must_use]`). Elle doit rester
  courte : quelques écritures disque. Une écriture unitaire par fichier temporaire puis
  renommage est déjà sûre et n'en a pas besoin.
- Une **activité** (`activity`) est longue. Elle n'empêche pas l'arrêt ; elle déclenche la
  confirmation du Ctrl+C et doit s'arrêter à son prochain point sûr quand
  `token().is_requested()` devient vrai, ou via `on_request` pour relier une annulation
  existante. Elle dispose de 10 s, puis le processus se termine (le travail doit donc
  rester reprenable).
- `token().requested()` est une future, utilisable dans un `tokio::select!`.
- Une **activité gracieuse** (`graceful_activity`) est une activité dont l'arrêt
  enregistre le travail, par exemple une capture audio qui se finalise. Ctrl+C l'arrête
  sans poser de question.
- Un **processus enfant non interactif** se lance ainsi :

  ```rust
  command.stdin(Stdio::null());
  nemo_shutdown::process::isolate(&mut command); // hors du groupe du terminal
  let mut child = command.spawn()?;
  let guard = nemo_shutdown::process::supervise("processus FFmpeg", &child);
  // boucle de surveillance :
  if nemo_shutdown::token().is_requested() {
      guard.terminate(); // tout le groupe, petits-enfants compris
      let _status = child.wait();
      return Err(/* erreur « arrêt demandé » */);
  }
  ```

  L'enfant ne reçoit plus le Ctrl+C du terminal, si bien qu'un « non » à la question
  le laisse vraiment continuer. Il compte comme une activité, et son groupe est terminé
  si Nemo quitte avant lui : pas d'orphelin. Un enfant isolé ne doit pas lire le
  terminal. Les programmes interactifs (installateurs, `sudo`, éditeur, Git) ne sont
  donc pas isolés.
- Un **processus enfant au premier plan** (installateur, éditeur, sous-commande
  `nemo`) garde le terminal : `process::foreground_child(libellé, &mut commande)`.
  Tant qu'il tourne, Ctrl+C lui appartient : Nemo ne pose aucune question et ne
  quitte pas. SIGTERM et la fermeture du terminal lui sont transmis. L'issue vaut
  `Success`, `Failed(code)` ou `Interrupted` ; sur `Interrupted`, l'appelant ne lance
  pas la suite et renvoie `nemo_shutdown::Interrupted`, que le binaire traduit en
  code 130 sans message d'erreur.
- Ses flux se lisent avec `process::spawn_capture(flux, politique)`, qui les draine
  en entier. Chaque flux choisit sa politique : `CapturePolicy::Complete { max }`
  pour une sortie analysée (refusée au-delà), `Diagnostic` (début et fin) pour
  stderr, `Discard { keep_tail }` pour une sortie bavarde qui ne doit jamais faire
  échouer l'outil. Un échec se formule avec `process::failure_message(programme,
  statut, &stderr)` : la dernière ligne de l'outil, souvent la vraie erreur, y
  figure toujours.
- Un traitement suivi par un job (transcription, normalisation, extraction) qui échoue
  après une demande d'arrêt est marqué **interrompu** (`interrupt_after_shutdown`),
  pas échoué.
- Une transaction SQLite unique est déjà atomique : elle n'a pas besoin de protection.
  On protège les séquences fichier + base (écriture d'artefact, puis indexation et
  mise à jour du job).

Déjà branchés :
- **Opérations IA** : activité et annulation coopérative nemo-ai, dans
  `execute_on_engine`.
- **Processus externes isolés et supervisés** : Whisper (`whisper-cli` et worker
  faster-whisper) dans `nemo-asr`, FFmpeg/ffprobe dans `nemo-media`, outils PDF
  (pdftotext, pdfimages, pdftoppm, tesseract) dans `nemo-docs`, Typst dans
  `pdf_export`.
- **Activités** :
  - transcription, normalisation, extraction PDF, préparation du digest et
    reconstruction de l'index ;
  - téléchargement de modèle ASR (il s'arrête entre deux blocs et garde le fichier
    `.partial`) ;
  - serveurs web locaux ;
  - capture audio (activité gracieuse portée par `ActiveAudioCapture` ; les boucles du
    CLI testent `shutdown_requested()`).
- **Protections** :
  - import, sauvegarde et restauration ;
  - artefacts et revue du digest, adoption des notes, paquet préparé ;
  - enregistrement de la transcription et de l'extraction, révision de transcription ;
  - finalisation de capture, installation de modèle.

`nemo-ai` reste sans dépendance à `nemo-shutdown` : le pont est fait dans `nemo-app`.

### Notifications : signaler une attente

`nemo-notify` est installé par `nemo-cli` (`cli/notifications.rs`) seulement en mode
interactif. Ailleurs (bibliothèques, tests, `--json`), ses fonctions ne font rien : les
appeler est toujours sûr.

- **Fin de commande** : rien à faire. `cli::run` notifie la fin ou l'échec avec le
  temps de travail actif (`nemo_notify::active_time()`).
- **Question posée à l'utilisateur** : garder `nemo_notify::awaiting_input(question)`
  pendant l'attente. Un rappel part après `notifications.input_wait_seconds`, et le
  temps d'attente est retiré du temps actif. Les prompts de `interactions.rs` et la
  question de Ctrl+C le font déjà.
- **Boucle interactive sans question précise** (contrôle de capture) :
  `nemo_notify::interaction()` retire le temps du décompte, sans rappel.
- **Focus** : `focus::monitor()` active le *focus reporting* pendant une opération
  longue (les reporters de progression le font). Le moniteur lit `/dev/tty` en mode
  non canonique : tout code qui lit le clavier touche par touche prend d'abord un
  `focus::pause()` (déjà fait par `FunctionKeyReader`). `restore_terminal()` est
  appelé en fin de commande et avant `process::exit` (hook `nemo_shutdown::on_exit`).
- **Contenu** : titre et corps courts, sans secret ni contenu de document. Passer les
  messages d'erreur par `nemo_core::redact_secrets`.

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
9. Une commande proposée à l'utilisateur (aide, message d'erreur, récapitulatif, téléchargement) qui porte une valeur connue à l'exécution se construit avec le catalogue `crates/nemo-cli/src/cli/hints.rs`, jamais par `format!` : il cite chaque valeur pour le shell, écrit `--option=valeur` quand la valeur commence par `-`, et son test fait passer chaque entrée par le parseur de la CLI. Une nouvelle entrée s'ajoute aussi à `catalogue()`, dans les tests du module.
10. Une commande sans valeur s'écrit en toutes lettres, entre accents graves, ou seule sur sa ligne dans un exemple d'aide. `command_scan_tests` lit les chaînes du code et la documentation (`README.md` et `docs/`, hors `releases/` et `specification/`), et fait passer chaque commande par le parseur. Il refuse aussi une mention `nemo <commande>` hors accents graves, qu'il ne saurait pas délimiter, et un emplacement `{…}` : la valeur passe alors par le catalogue. Seule exception, une crate qui ne voit pas la CLI peut citer un identifiant qui n'a jamais besoin de guillemets (référence courte, mot-clé), déclaré dans la table `PLACEHOLDERS` du test.
11. Un argument dont le domaine fixe les valeurs (outil, modèle ou moteur ASR, type de fournisseur, capacité) se déclare avec un parseur de `crates/nemo-cli/src/cli/commands/values.rs`, ou avec un `ValueEnum` pour une liste propre à la CLI. Le parseur reprend la règle du dispatch et son message : une valeur inconnue est refusée avant toute action, et les tests du catalogue et du scan la voient.
12. Une commande déplacée garde son ancienne variante, cachée (`#[command(hide = true)]`, arguments `MovedArgs`), et ajoute le couple ancien chemin, nouveau chemin à la table `Moved` de `crates/nemo-cli/src/cli/moved.rs`, que `moved::of` route avant toute lecture des réglages. Les tests vérifient que chaque commande cachée figure dans la table, que chaque remplacement existe et que chaque ancienne forme nomme le sien. Le scan refuse l'ancienne forme dans le code et dans la documentation, sauf dans un paragraphe qui la présente comme ancienne.
13. Une valeur saisie au clavier passe par `ask` (`crates/nemo-cli/src/cli/prompter.rs`) avec sa règle de validation. Une saisie que l'utilisateur peut corriger rend `Refusal::Invalid` : la raison s'affiche et la question revient, sans limite d'essais, et rien n'est enregistré. Seule une erreur indépendante de la saisie (`Refusal::Abort`, fin de l'entrée, Ctrl+C) arrête la commande. La question reçoit un `Prompter` : `Terminal` en production, `Script` dans les tests, qui rejouent une saisie refusée puis acceptée. Un texte libre sans règle (avis, motif) peut rester une simple ligne.
14. Une commande qui modifie le registre des fournisseurs passe par `update_provider_registry` (`crates/nemo-cli/src/cli/configuration/providers.rs`), qui appelle `AiConfigStore::update` : verrou exclusif `ai/.providers.lock`, registre relu à jour, changement, validation, écriture atomique. La fermeture reçoit le registre frais, jamais la copie lue plus tôt, et ne fait ni saisie ni appel réseau : un flux long recueille d'abord les réponses, puis applique tout en une transaction. Une lecture (`load`) n'écrit jamais ; `save` n'est pas public.
15. Toute opération sur une clé de fournisseur passe par `AiConfigStore` (`store_profile_credential`, `copy_*`, `delete_*`, `rebind`) ou par son `credential_resolver()` pour la lire : jamais par `SecretStore` directement. Le store tient le registre `ai/credential-bindings.toml`, qui lie chaque clé à l'adresse pour laquelle elle a été saisie ; `update` retire les clés que la modification rend sans objet et rend leur compte (`CredentialCleanup`), qu'`update_provider_registry` annonce. Une commande ne retire donc jamais elle-même la clé d'une cible qu'elle change, et n'appelle aucune méthode de clé dans la fermeture d'`update` : le verrou n'est pas réentrant. Les tests unitaires de la CLI reçoivent un coffre en mémoire par répertoire de configuration (`test_secret_store`) ; ceux de `nemo-ai` aussi, par défaut.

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

Le catalogue canonique se trouve dans `crates/nemo-deps/src/catalog.rs` (`RESOURCE_CATALOG`).
Une modification de dépendance doit mettre à jour, selon le cas :

1. `ResourceId` et son tableau exhaustif `ResourceId::ALL` (`model.rs`) ;
2. `ResourceSpec` : fonctionnalité, importance, stratégie de vérification (`Probe`) et arguments ;
3. les `Candidate` par plateforme, leur capacité et leurs prérequis ;
4. les tests de catalogue, de plateforme, d'unicité et de cohérence du graphe ;
5. `docs/dependencies.md` et les guides utilisateur lorsque le comportement visible change.

Les niveaux `Required` et `Optional` définissent les dépendances racines de
Doctor. `Conditional` décrit un prérequis (outil de build, téléchargeur ou
gestionnaire) qui n'est contrôlé que s'il est atteignable depuis un candidat de
résolution pertinent sur la plateforme courante. Ne crée pas de liste parallèle
dans `nemo-cli`, `nemo-app` ou un guide utilisateur.

Les stratégies `Probe` sont interprétées par `crates/nemo-deps/src/detect.rs`
et, à la frontière CLI, par `crates/nemo-cli/src/cli/dependency_commands.rs`. Toute nouvelle variante doit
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
