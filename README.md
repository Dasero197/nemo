# Nemo

> **Assistant académique local-first** — transcription, extraction, digest IA, quiz et export PDF. Aucun service cloud n'est requis; des fournisseurs LLM distants sont optionnels.

![Dernière release](https://img.shields.io/github/v/release/Dasero197/nemo?style=for-the-badge&logo=github)
![GitHub Repo stars](https://img.shields.io/github/stars/Dasero197/nemo?style=for-the-badge&color=ffd700&logo=github)
![GitHub forks](https://img.shields.io/github/forks/Dasero197/nemo?style=for-the-badge&color=orange&logo=github)
![GitHub issues](https://img.shields.io/github/issues/Dasero197/nemo?style=for-the-badge&color=red&logo=github)
![GitHub last commit](https://img.shields.io/github/last-commit/Dasero197/nemo?style=for-the-badge&color=success&logo=github)
![Visites](https://komarev.com/ghpvc/?username=Dasero197-nemo&label=VISITES&color=blue&style=for-the-badge)

[![CI](https://github.com/Dasero197/nemo/actions/workflows/ci.yml/badge.svg)](https://github.com/Dasero197/nemo/actions/workflows/ci.yml)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL%20v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)

---

## Un projet personnel, partagé avec la communauté

J'ai créé Nemo pour répondre à un besoin personnel : je reprends mes études après avoir arrêté en 2019 et je voulais un outil pour organiser mes cours et mon travail, suivre clairement mon évolution et garder mes ressources au même endroit. Au départ, le projet n'était pas destiné à être public. En le développant, j'ai pensé qu'il pourrait aussi aider d'autres personnes ; j'ai donc choisi de le partager avec la communauté.

Nemo reste un **projet personnel en développement**, et non un produit commercial ou un service hébergé. J'y ai consacré beaucoup de travail et j'en suis satisfait, mais le projet est encore jeune : il reste des améliorations à faire, des idées à explorer et des cas d'usage à mieux comprendre. Les retours, suggestions et contributions sont les bienvenus, sans garantie de calendrier ni de réalisation.

> **Version actuelle :** le workspace Nemo est en version `0.5.0`. Avant la version `1.0`, les fonctionnalités et interfaces peuvent encore évoluer, y compris de manière incompatible. Les évolutions publiées sont suivies dans le [changelog](./CHANGELOG.md) ; les pistes de développement sont présentées dans la [vision du projet](./docs/project-vision.md).

Pour en savoir plus sur l'origine de Nemo, son état actuel et les évolutions envisagées, consulte la [vision du projet](./docs/project-vision.md).

---

## Qu'est-ce que Nemo ?

Nemo est un outil en ligne de commande (CLI) qui aide les étudiants et enseignants à exploiter leurs ressources pédagogiques (PDF, audio, vidéo), avec un stockage local et sans service cloud obligatoire. Un fournisseur LLM distant reste optionnel :

- 📁 **Organise** vos années, cours et séances
- 🎙️ **Transcrit** localement les enregistrements audio/vidéo avec une architecture à deux moteurs (faster-whisper par défaut, whisper.cpp en alternative), profils par cours, récupération et révisions humaines
- 📄 **Extrait** le texte des PDF (natif + OCR)
- 🧠 **Génère des digests** (résumés structurés) via un LLM au choix (Claude, Gemini, OpenAI, Ollama…)
- ❓ **Crée des quiz** déterministes et les sert en web local
- 📑 **Exporte en PDF** pédagogique via [Typst](https://typst.app)
- 🔒 **Stockage local par défaut** dans un vault — les fichiers ne sont pas chiffrés par Nemo

---

## Table des matières

- [Un projet personnel, partagé avec la communauté](#un-projet-personnel-partagé-avec-la-communauté)
- [Prérequis](#prérequis)
- [Dépendances natives requises sous Linux](#dépendances-natives-requises-sous-linux)
- [Installation rapide](#installation-rapide)
- [Démarrage en 5 minutes](#démarrage-en-5-minutes)
- [Fonctionnalités](#fonctionnalités)
- [Configuration LLM](#configuration-llm)
- [Documentation complète](#documentation-complète)
- [Contribuer](#contribuer)
- [Licence et usage commercial](#licence-et-usage-commercial)

---

## Prérequis

| Composant | Rôle | Importance |
|-----------|------|------------|
| Système | Linux x86_64, macOS x86_64/Apple Silicon, Windows x86_64 pour les releases officielles | Cibles publiées |
| [FFmpeg](https://ffmpeg.org/) et FFprobe | Inspection, lecture, normalisation et traitements audio | Requis pour les fonctions audio concernées |
| Worker faster-whisper ou `whisper-cli` | Moteur ASR local sélectionné | Requis selon `asr.default_engine` ; faster-whisper est actuellement fourni manuellement |
| Modèle ASR (`tiny` à `large-v3`) | Poids locaux du moteur | Téléchargés depuis des révisions Hugging Face épinglées, puis vérifiés avant installation |
| [Poppler](https://poppler.freedesktop.org/) | Extraction PDF (`pdftotext`, `pdfimages`, `pdftoppm`) | Requis pour l'extraction PDF |
| [Tesseract](https://github.com/tesseract-ocr/tesseract) | OCR complémentaire des PDF image | Optionnel |
| [Typst](https://typst.app/) | Compilation des supports PDF | Optionnel |
| Ollama / llama.cpp | Fournisseurs LLM locaux | Optionnels ; configuration séparée |
| ALSA et D-Bus (Linux) | Bibliothèques natives nécessaires au chargement du binaire Linux ; audio CPAL et trousseau Secret Service | Requises au runtime ; contrôlées avant installation, distinctes des outils externes `nemo-deps` |
| Clé API LLM | Fournisseur distant | Optionnelle |

Après l'installation de Nemo, lance `nemo doctor` pour inspecter le vault et les
outils externes. Le catalogue intégré permet d'afficher les sources connues
(`nemo deps list`) et de préparer l'installation des composants automatisables.
Le worker faster-whisper est actuellement une dépendance fournie par l'utilisateur
et les modèles ASR peuvent être téléchargés par Nemo depuis les révisions Hugging
Face épinglées dans son catalogue, avec vérification cryptographique avant leur
publication dans le cache. Consulte le [guide ASR](./docs/asr.md) avant de préparer
une installation de transcription.
L'installation affiche son plan et demande une confirmation ; en mode non
interactif, utilise explicitement `--yes`. Consulte le [guide des dépendances](./docs/dependencies.md)
pour les limites par plateforme et les prérequis de compilation.

### Dépendances natives requises sous Linux

Les archives Linux de Nemo sont des binaires liés dynamiquement. Deux bibliothèques
runtime doivent donc être disponibles pour que le chargeur Linux puisse démarrer
Nemo :

- `libasound.so.2` : backend ALSA de CPAL, utilisé par les fonctions de capture audio ;
- `libdbus-1.so.3` : bibliothèque cliente D-Bus liée au backend Secret Service du trousseau système (`keyring`).

Ces bibliothèques sont fréquemment déjà installées sur une édition de bureau
Ubuntu/Fedora/Arch, car elles font partie des piles audio et desktop courantes.
Elles ne sont toutefois pas garanties sur une installation serveur/minimale ou
dans un conteneur. L'installateur Linux vérifie les dépendances ELF du binaire
avant de le copier dans `~/.local/bin` et indique les bibliothèques absentes.

La bibliothèque cliente D-Bus ne signifie pas que le démon D-Bus ou un
trousseau Secret Service est déjà actif : elle permet au binaire de se charger ;
l'accès effectif au trousseau nécessite ensuite une session et un fournisseur
Secret Service disponibles.

Installe les paquets runtime correspondant à ta distribution :

**Ubuntu 24.04 LTS :**

```bash
sudo apt update
sudo apt install -y libasound2t64 libdbus-1-3
```

Sur Ubuntu 22.04 et les versions antérieures qui ne proposent pas le paquet
`t64`, utilise `libasound2` à la place de `libasound2t64` :

```bash
sudo apt install -y libasound2 libdbus-1-3
```

**Fedora :**

```bash
sudo dnf install -y alsa-lib dbus-libs
```

**Arch Linux :**

```bash
sudo pacman -Syu --needed alsa-lib dbus
```

Les paquets `-dev` / `-devel` ne sont pas nécessaires pour utiliser une release
précompilée ; ils servent à compiler les dépendances natives depuis les sources.

Pour diagnostiquer d'autres bibliothèques partagées absentes, exécute :

```bash
ldd "$HOME/.local/bin/nemo" | grep 'not found' || true
```

Si une bibliothèque est indiquée `not found`, installe le paquet runtime qui la
fournit puis relance `nemo --version`. Les bibliothèques natives nécessaires au
chargement du binaire doivent être installées avant de pouvoir lancer
`nemo doctor` ou `nemo deps`.

---

## Installation rapide

### Option A — Installation depuis une release (Linux / macOS)

Télécharge et installe le dernier binaire publié depuis GitHub Releases. Le script vérifie la somme SHA-256 avant installation :

```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```
Le script détecte l'OS et l'architecture, installe ou met à jour Nemo dans `~/.local/bin` et ajoute ce dossier aux fichiers de démarrage des shells connus. Ouvre un nouveau terminal après installation. Une release publiée est nécessaire.

**Options :**

```bash
# Installer une version spécifique
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash -s -- --version v0.5.0

# Sans modifier le PATH automatiquement
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash -s -- --no-path
```

Sur Windows PowerShell :

```powershell
irm https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.ps1 | iex
```

### Option B — Téléchargement manuel

Télécharge l'archive correspondante depuis la [page des Releases](https://github.com/Dasero197/nemo/releases/latest) :

| Plateforme | Fichier |
|-----------|---------|
| Linux x86_64 | `nemo-linux-x86_64.tar.gz` |
| macOS Apple Silicon | `nemo-macos-aarch64.tar.gz` |
| macOS Intel | `nemo-macos-x86_64.tar.gz` |
| Windows x86_64 | `nemo-windows-x86_64.zip` |

### Option C — Compilation depuis les sources

```bash
git clone https://github.com/Dasero197/nemo.git
cd nemo
cargo build --release --bin nemo
# Le binaire est dans target/release/nemo
```

### Mise à jour

Nemo vérifie périodiquement si une nouvelle release est disponible et affiche la
commande de mise à jour au démarrage. Une vérification réussie est mémorisée
pendant 24 heures ; en cas d'échec réseau, Nemo réessaie au plus tôt une heure
plus tard et reste utilisable hors ligne. Désactive cette vérification avec
`nemo config defaults set update.check false` (ou `NEMO_NO_UPDATE_CHECK=1`).

Pour forcer la vérification et lancer la mise à jour directement depuis Nemo,
utilise `nemo upgrade`. Cette commande ignore le cache et le réglage de
vérification automatique, télécharge le dernier installateur officiel depuis
GitHub et l'exécute ; l'installateur vérifie la somme SHA-256 de l'archive
avant de remplacer le binaire et affiche la progression du téléchargement.
Sur Windows, il termine le remplacement après la fermeture de la commande Nemo.

Pour tester le parcours de mise à jour sans publier de release ni modifier une
installation, lance les tests avec des réponses HTTP locales et un installateur
factice :

```bash
cargo test --locked -p nemo-cli --bin nemo update::tests
```

La mise à jour manuelle via script reste disponible :
```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```
Sur Windows, relance la commande PowerShell de l'option A pour installer la dernière version.

### Désinstallation complète (vaults préservés)

Linux et macOS :

```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/uninstall.sh | bash
```

Windows PowerShell :

```powershell
irm https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/uninstall.ps1 | iex
```

Le désinstalleur retire le binaire, les préférences, les profils fournisseurs, les identifiants des profils fournisseurs configurés dans le trousseau système, les logs hors vault, les caches Nemo et les ajouts Nemo au `PATH`. Il préserve le vault par défaut ainsi que tout vault situé ailleurs. Les dépendances système partagées (FFmpeg, Poppler, Tesseract, Typst, Ollama, etc.) ne sont pas désinstallées. Les emplacements personnalisés définis par `NEMO_LOG_DIR`, `NEMO_WHISPER_CPP_SOURCE` ou `NEMO_WHISPER_CLI_BIN` en dehors des répertoires Nemo standard ne sont pas supprimés automatiquement. Si tu utilises des chemins XDG personnalisés sous Linux ou macOS, relance le désinstalleur avec les mêmes variables `XDG_CONFIG_HOME`, `XDG_DATA_HOME` et `XDG_CACHE_HOME` qu'à l'installation. Si le registre fournisseurs existe mais que le binaire Nemo est absent ou que le nettoyage du trousseau échoue, le désinstalleur s'arrête avant de supprimer les données afin de ne pas laisser silencieusement des identifiants orphelins. Sur Linux/macOS, `--dry-run` permet de prévisualiser les suppressions et `--yes` évite la confirmation interactive ; sous Windows, utilise `-DryRun` et `-Yes`.

---

## Démarrage en 5 minutes

Consulte le guide complet, qui détaille chaque étape et ses mécanismes :
**[guide de démarrage](./docs/getting-started.md)**.

```bash
# 1. Vérifier l'installation et les dépendances (aucun vault nécessaire)
nemo doctor
nemo deps list

# Installer les dépendances principales après confirmation du plan
nemo deps install --needed
# Ajouter aussi les outils optionnels (OCR, export Typst, runtimes locaux)
nemo deps install --all
```

`nemo doctor` peut être exécuté avant `nemo setup` ou `nemo init` : il contrôle
les dépendances système et signale le vault comme `not_configured` tant qu'il
n'a pas été initialisé.

Le catalogue, les prérequis par plateforme et les limites des installateurs sont
expliqués dans [Gestion des dépendances](./docs/dependencies.md).

```bash
# 2. Configurer Nemo pas à pas (vault, fuseau horaire, fournisseur IA facultatif)
nemo setup
# Ou initialiser manuellement un vault à un emplacement choisi :
# nemo --vault ~/mon-vault init

# 3. Découvrir toutes les commandes et options disponibles
nemo discover
nemo discover --command digest      # un sous-arbre
nemo discover --json                # arbre complet pour scripts et agents IA

# 4. Organiser : année → cours → séance (chaque création devient le contexte courant)
nemo year new "2025-2026"
nemo course new "Algorithmes et structures de données"
nemo session new --title "Intro aux graphes"
nemo context show

# 5. Importer les sources de la séance courante
nemo doc add cours-graphes.pdf --source professor_material
nemo doc add enregistrement.m4a --source professor_lecture
# (ou enregistrer directement : nemo ingest record)

# 6. Transcrire l'audio puis valider la transcription
nemo transcribe <ref-audio>
nemo transcript edit <ref-audio>       # facultatif : corriger
nemo transcript validate <ref-audio>   # crée la révision approuvée utilisée par le digest

# 7. Générer le digest de la séance (fournisseur IA requis)
nemo digest prepare
nemo digest run

# 8. Relire et approuver les éléments du digest
nemo iter start digest --run <run-ref>

# 9. Notions, questions, quiz
nemo topics suggest
nemo iter start topics
nemo questions generate --run <run-ref>
nemo iter start questions
nemo quiz

# 10. Exporter un support PDF et sauvegarder le vault
nemo build --profile understanding --open
nemo backup --verify
```

Les références (`<ref-audio>`, `<run-ref>`) sont affichées par les commandes
précédentes et dans leurs suggestions « Étape suivante ».

---

## Fonctionnalités

Les commandes de `nemo --help` sont regroupées dans l'ordre du parcours :
démarrage et configuration, organisation, sources, étude IA et revue,
recherche, PDF, puis traitements, sauvegardes et historique.

### Installation, configuration et diagnostic

- **Catalogue déclaratif** : dépendances requises, optionnelles et prérequis conditionnels décrits dans `nemo-deps`.
- **Diagnostic cohérent** : `nemo doctor` utilise le catalogue pour choisir quoi vérifier selon la plateforme, les chemins et les outils réellement nécessaires.
- **Installation guidée** : `nemo deps list` et `nemo deps install --needed|--all`, avec aperçu, confirmation et recommandations manuelles lorsque l'installation automatisée n'est pas déclarée.
- **Configuration** : `nemo setup` (assistant), `nemo config` (fournisseurs IA, defaults utilisateur, ASR) et `nemo upgrade`.

### Organisation et sources

- **Années / Cours / Séances** : organisation hiérarchique et contexte courant persistant (`nemo context`, `nemo today`)
- **Import de documents** : PDF, images, audio, vidéo, texte — provenance explicite (`--source`) et déduplication SHA-256 ; enregistrement micro avec `nemo ingest record`
- **Transcription ASR** : faster-whisper (défaut) ou whisper.cpp, préflight, correction humaine et révisions immuables
- **Extraction PDF** : texte natif + OCR page par page, artefacts versionnés

### Étude assistée par IA et revue

- **Moteur IA unique `nemo-ai`** : toutes les opérations IA (digest, questions sources, enrichissement, brouillons de questions, suggestions de topics) passent par le même moteur — budgets, quotas, retries, fallbacks, checkpoints et usage enregistré
- **Digest adaptatif** : One-Shot ou Map-Reduce selon la taille du corpus ; `digest plan` et `digest estimate` montrent le plan sans appel fournisseur
- **Relance sans recalcul** : relancer une opération sur des entrées identiques renvoie le résultat existant ; une opération interrompue reprend depuis ses checkpoints ; `--recompute` force un recalcul
- **Enrichissement explicite** : compléments pédagogiques hors sources uniquement avec `digest run --enrich` (ou le default `digest.enrichment`), marqués et soumis à revue
- **Multi-fournisseurs** : Anthropic, Gemini, OpenAI, OpenAI-compatible, Ollama, llama.cpp
- **Revue humaine** : approve/reject/edit de chaque élément du digest, revue interactive `nemo iter` pour le digest, les topics et les questions
- **Taxonomie des topics** : hiérarchie, relations, suggestions IA à accepter ou rejeter
- **Suivi IA** : `nemo ai list|show` inspectent les opérations et leurs checkpoints, `nemo ai usage` la consommation

### Quiz et export

- **Banque de questions** : QCM versionnés, générés depuis un digest approuvé ou créés à la main, utilisables après approbation
- **Quiz** : quiz déterministe dans le terminal (`nemo quiz`) ou dans le navigateur (`nemo quiz web`), statistiques locales (`nemo stats`), export Anki
- **Export PDF** : via Typst, profils pédagogiques, thèmes personnalisables, manifeste de provenance

### Sécurité et traçabilité

- **Vault local** : données stockées en clair sur ta machine; Nemo ne chiffre ni la base ni les documents
- **Runs immuables** : aucun écrasement des sources originales
- **Sauvegardes et historique** : `nemo backup`/`nemo restore` vérifiés par empreintes, historique Git du vault (`nemo history`) sans médias binaires
- **Import et export** : `nemo export` / `nemo import` transportent une année, un cours, une séance ou un document entre vaults dans un package `.nemo-pack` fortement compressé, éventuellement chiffré par phrase secrète, contrôlé par un code à transmettre à part, et appliqué de façon transactionnelle sans jamais dupliquer un document déjà présent ni écraser une donnée locale
- **Identifiants fournisseurs** : trousseau système quand disponible, sinon variable d'environnement référencée dans le profil

> **Confidentialité :** le stockage local n'est pas du chiffrement. Protège ton appareil et ton vault avec les mécanismes de chiffrement du système d'exploitation et des sauvegardes. Si tu configures un fournisseur LLM distant, les contenus envoyés pour génération quittent ta machine et sont soumis aux conditions de ce fournisseur. L'utilisation d'un fournisseur local évite cet envoi pour ces traitements.

---

## Configuration LLM

```bash
# Anthropic / Claude
export ANTHROPIC_API_KEY="sk-..."
nemo config providers add claude-main \
  --kind anthropic \
  --model claude-opus-4-5 \
  --api-key-env ANTHROPIC_API_KEY \
  --default

# Google / Gemini
export GEMINI_API_KEY="AIza..."
nemo config providers add gemini-main \
  --kind gemini \
  --model gemini-2.0-flash \
  --api-key-env GEMINI_API_KEY

# Ollama (local, aucune clé requise)
nemo config providers add ollama-local \
  --kind ollama \
  --model llama3.2

# Vérifier les profils configurés
nemo config providers list
```

---

## Documentation complète

| Document | Description |
|----------|-------------|
| [docs/project-vision.md](./docs/project-vision.md) | Origine, statut et pistes d'évolution de Nemo |
| [docs/README.md](./docs/README.md) | Index de toute la documentation |
| [docs/getting-started.md](./docs/getting-started.md) | Guide de démarrage utilisateur |
| [docs/dependencies.md](./docs/dependencies.md) | Catalogue, installation et diagnostic des dépendances externes |
| [docs/asr.md](./docs/asr.md) | Moteurs ASR, modèles, Transcribe Sets et limites de disponibilité |
| [docs/asr-benchmarks.md](./docs/asr-benchmarks.md) | Mesures ASR de référence et protocole de comparaison |
| [docker/dependency-lab/README.md](./docker/dependency-lab/README.md) | Laboratoire Docker multi-distribution et tests du build local |
| [docs/dependency-lab-local-build.md](./docs/dependency-lab-local-build.md) | Compiler une fois et tester le build local sur Ubuntu, Fedora et Arch |
| [docs/releases/v0.5.0.md](./docs/releases/v0.5.0.md) | Notes de publication de la version 0.5.0 |
| [docs/releases/v0.4.0.md](./docs/releases/v0.4.0.md) | Notes de publication de la version 0.4.0 |
| [docs/releases/v0.3.0.md](./docs/releases/v0.3.0.md) | Notes de publication de la version 0.3.0 |
| [docs/releases/v0.2.2.md](./docs/releases/v0.2.2.md) | Notes de publication de la version 0.2.2 |
| [docs/releases/v0.2.1.md](./docs/releases/v0.2.1.md) | Notes de publication de la version 0.2.1 |
| [docs/releases/v0.2.0.md](./docs/releases/v0.2.0.md) | Notes de publication de la version 0.2.0 |
| [docs/cli-reference.md](./docs/cli-reference.md) | Référence exhaustive de toutes les commandes |
| [docs/cli-defaults-and-context.md](./docs/cli-defaults-and-context.md) | Defaults utilisateur et contexte courant (année, cours, séance) |
| [docs/llm-providers.md](./docs/llm-providers.md) | Configuration des fournisseurs LLM |
| [docs/topics.md](./docs/topics.md) | Taxonomie des notions et suggestions assistées |
| [docs/questions-and-quizzes.md](./docs/questions-and-quizzes.md) | Banque de questions et quiz |
| [docs/review-iterations.md](./docs/review-iterations.md) | Revue humaine interactive (`nemo iter`) |
| [docs/pdf-export.md](./docs/pdf-export.md) | Export PDF et thèmes Typst |
| [docs/import-export.md](./docs/import-export.md) | Packages `.nemo-pack` : exporter et importer des contenus entre vaults |
| [docs/developer-guide.md](./docs/developer-guide.md) | Guide d'onboarding développeur |
| [docs/architecture.md](./docs/architecture.md) | Architecture du projet (pour les développeurs) |
| [docs/nemo-ai-engine.md](./docs/nemo-ai-engine.md) | Moteur IA `nemo-ai` : exécution, checkpoints, reprise et usage |
| [CONTRIBUTING.md](./CONTRIBUTING.md) | Guide de contribution |
| [SECURITY.md](./SECURITY.md) | Politique de sécurité |
| [CODE_OF_CONDUCT.md](./CODE_OF_CONDUCT.md) | Code de conduite |
| [CHANGELOG.md](./CHANGELOG.md) | Historique des versions |

---

## Contribuer

Les contributions sont les bienvenues ! Consulte **[CONTRIBUTING.md](./CONTRIBUTING.md)** pour :

- Configurer l'environnement de développement
- Comprendre l'architecture en crates
- Les règles de code (Rust idiomatique, tests obligatoires)
- Le processus de PR et de revue

**Démarrage rapide pour les développeurs :**

```bash
git clone https://github.com/Dasero197/nemo.git
cd nemo
cargo check --workspace --all-targets --all-features
cargo test --workspace --all-features
```

---

## Licence et usage commercial

Nemo est distribué sous **[GNU Affero General Public License v3.0, version 3 uniquement (AGPL-3.0-only)](./LICENSE)**.

L'AGPL autorise notamment l'usage personnel **et commercial**, la modification et la redistribution, sous réserve de respecter ses conditions.

### Partage du code
- La redistribution d'une version modifiée doit respecter les obligations de source de l'AGPL.
- Si un opérateur met à disposition à distance une version modifiée, l'AGPL prévoit aussi une offre de son code source aux utilisateurs de cette version.
- L'AGPL ne contraint pas à publier les travaux simplement produits avec Nemo (par exemple des notes ou des PDF), et ne garantit pas une part des revenus.

### Licence commerciale
Une licence commerciale distincte peut être demandée au titulaire des droits pour une exception aux obligations de l'AGPL, notamment pour distribuer une intégration propriétaire. Sa disponibilité et ses conditions doivent être convenues avec les titulaires des droits; elle ne constitue pas une redevance automatique sur les usages commerciaux conformes à l'AGPL. Contact : [assogbadayane197@gmail.com](mailto:assogbadayane197@gmail.com).

> Si le projet veut ultérieurement imposer une redevance à tout usage commercial ou interdire cet usage, il faudra changer de modèle et de licence : ces restrictions ne sont pas compatibles avec la définition usuelle de l'open source.
