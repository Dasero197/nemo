# Dépendances externes et licences

Nemo distingue ses crates Rust des outils système qu'il exécute. Les outils
externes ne sont pas embarqués dans les archives de release : ils restent
installés et mis à jour par le système ou par leur mécanisme propre.

Depuis la version 0.2.0, le crate Rust `nemo-deps` est la source de vérité pour
le catalogue des dépendances externes. Il déclare leur fonctionnalité, leur
importance, leur méthode de vérification, leurs sources d'installation, leurs
plateformes et les prérequis de chaque candidat de résolution. `nemo doctor`,
`nemo deps list` et `nemo deps install` consomment ce même catalogue.

## Vue fonctionnelle du catalogue

| Fonctionnalité | Dépendances cataloguées | Importance |
|---|---|---|
| Audio | FFmpeg et FFprobe | Requises pour les fonctions audio qui les utilisent |
| Extraction PDF | Poppler : `pdftotext`, `pdfimages`, `pdftoppm` | Requis pour l'extraction PDF |
| Reconnaissance vocale | Worker faster-whisper ou `whisper-cli` selon le moteur ASR sélectionné | Le moteur sélectionné est requis ; l'autre reste optionnel |
| Modèles de transcription | Catalogue logique `nemo-asr` (`tiny` à `large-v3`) | Gérés séparément sous `nemo config asr model`, jamais par `nemo-deps` |
| OCR | Tesseract | Optionnel ; OCR complémentaire des PDF image |
| Export PDF | Typst | Optionnel ; compilation des supports |
| LLM local | Ollama et `llama-cli` (llama.cpp) | Optionnels ; les runtimes se configurent séparément |
| Construction de whisper.cpp | Git, CMake, compilateur C++, Make selon la plateforme | Conditionnels : nécessaires seulement si Nemo doit compiler whisper.cpp |
| Gestionnaire de paquets | APT, DNF, Pacman, Homebrew ou WinGet selon la cible | Conditionnel à la source de paquet retenue |

## Installation de Typst selon la distribution

Typst est une dépendance optionnelle utilisée pour compiler les exports PDF.
La résolution est spécifique à la distribution afin d'éviter de demander un
paquet `typst` qui n'est pas présent dans les dépôts APT Ubuntu ni dans les
sources DNF Fedora utilisées par les cibles de test :

| Plateforme | Méthode utilisée par `nemo deps install --all` |
|---|---|
| Ubuntu / Debian x86_64 avec APT | Archive officielle Linux x86_64 musl de Typst `v0.15.1` |
| Fedora / RHEL x86_64 avec DNF | Archive officielle Linux x86_64 musl de Typst `v0.15.1` |
| Arch Linux x86_64 | Paquet `typst` via Pacman |
| macOS Intel / Apple Silicon | Paquet `typst` via Homebrew |
| Windows x86_64 | Paquet `Typst.Typst` via WinGet |

Pour l'archive Linux, Nemo utilise le catalogue `nemo-deps` pour installer ou
vérifier `curl`, `tar` et `xz`, télécharge l'asset épinglé depuis la release
`typst/typst`, vérifie la présence du binaire attendu dans l'archive, puis
installe `typst` dans `~/.local/bin` sans écraser un fichier existant. Si ce
répertoire vient d'être ajouté au profil du shell, ouvre un nouveau terminal
ou actualise `PATH` avant d'appeler directement `typst`.

## Bibliothèques natives nécessaires au démarrage sous Linux

Les bibliothèques qui doivent être chargées par le linker ELF avant l'entrée dans
`main` ne peuvent pas être réparées par `nemo doctor` ou `nemo deps` : le processus
Nemo ne démarre pas tant qu'elles sont absentes. Elles sont donc des prérequis du
binaire et doivent être vérifiées avant son lancement, séparément des outils
externes gérés par `DEPENDENCY_CATALOG`. Le script `scripts/install.sh` exécute
`ldd` sur le binaire téléchargé avant de l'installer et refuse de poursuivre si
une bibliothèque partagée manque ; `nemo doctor` ne peut pas remplacer ce contrôle
car il ne peut pas démarrer dans ce cas.

Les releases Linux actuelles ont au minimum ces deux dépendances natives :

| Bibliothèque | Origine dans Nemo | Ubuntu 24.04 | Fedora | Arch Linux |
|---|---|---|---|---|
| `libasound.so.2` | Backend ALSA de CPAL (`nemo-media`) | `libasound2t64` | `alsa-lib` | `alsa-lib` |
| `libdbus-1.so.3` | Backend Secret Service de `keyring` | `libdbus-1-3` | `dbus-libs` | `dbus` |

Elles sont fréquemment présentes sur les installations de bureau, mais ne sont
pas garanties sur les installations serveur/minimales ni dans les conteneurs.
Le paquet D-Bus fournit ici la bibliothèque cliente partagée ; le démon D-Bus et
un fournisseur Secret Service (par exemple GNOME Keyring) sont nécessaires
uniquement pour accéder effectivement au trousseau de session.

Commandes de réparation pour les systèmes minimaux :

```bash
# Ubuntu 24.04
sudo apt update && sudo apt install -y libasound2t64 libdbus-1-3

# Ubuntu 22.04 et versions antérieures (sans paquet ALSA t64)
sudo apt update && sudo apt install -y libasound2 libdbus-1-3

# Fedora
sudo dnf install -y alsa-lib dbus-libs

# Arch Linux
sudo pacman -Syu --needed alsa-lib dbus
```

Pour afficher l'ensemble des bibliothèques ELF manquantes sur une installation :

```bash
ldd "$HOME/.local/bin/nemo" | grep 'not found' || true
```

Cette liste concerne les dépendances de chargement connues de la release ; elle
ne remplace pas une vérification `ldd` après évolution du graphe de dépendances
Rust ou du packaging natif. Les conteneurs du laboratoire incluent ces deux
bibliothèques pour permettre de tester le CLI et `nemo-deps` sans être bloqués
avant le démarrage.

Les qualificatifs `Required`, `Optional` et `Conditional` décrivent le contrat
technique, pas une obligation d'installer tous ces outils sur chaque machine.
Les dépendances requises sont liées à une fonctionnalité donnée : Nemo reste
utilisable sans Tesseract si l'OCR n'est pas utilisé, par exemple. Les éléments
conditionnels ne sont pas des prérequis globaux et ne doivent pas être signalés
comme manquants lorsqu'aucune installation ne les nécessite.

## Commandes utilisateur

```bash
# Vérifier l'état du vault et les outils externes
nemo doctor

# Voir les dépendances, leur état et les stratégies disponibles sur cette cible
nemo deps list

# Installer les dépendances Required manquantes et leurs prérequis
nemo deps install --needed

# Inclure également les dépendances Optional du catalogue
nemo deps install --all
```

`nemo doctor` est une commande de diagnostic en lecture seule. Elle vérifie
les dépendances système issues de `nemo-deps`, même avant l'initialisation du
premier vault. Lorsqu'un vault est configuré et ouvrable, elle ajoute les contrôles
applicatifs (droits d'écriture, espace disque, intégrité SQLite, clés étrangères,
FTS5 et migrations). Si aucun vault n'existe, elle affiche un statut informatif
et recommande `nemo setup` ou `nemo init` sans interrompre le diagnostic système.
Un vault existant mais invalide reste une erreur : le rapport conserve néanmoins
les contrôles système. Le mode `--full` ajoute uniquement une entrée informative (`full_mode`) qui
confirme qu'aucun benchmark ou traitement lourd n'est lancé implicitement. Il
ne lance pas de vérification spécialisée supplémentaire par rapport à `nemo doctor`.

Le diagnostic prend comme racines toutes les entrées `Required` et `Optional`
du catalogue. Pour une dépendance absente, il résout le candidat disponible
sur la plateforme et le gestionnaire détectés, puis suit uniquement les
prérequis déclarés par ce candidat. Les entrées `Conditional` ne sont donc
présentées que lorsqu'elles sont nécessaires à un plan effectif. Par exemple,
Git, CMake et les outils de compilation ne sont signalés que si Nemo doit
construire whisper.cpp ; Homebrew ou WinGet ne sont nécessaires que lorsqu'une
installation s'appuie sur eux.

Une dépendance requise absente déclenche un avertissement associé à sa
fonctionnalité ; une dépendance optionnelle absente est signalée comme telle.
Un contrôle de `doctor` ne modifie jamais l'environnement et ne télécharge pas
aucun modèle ASR.

`nemo deps install --needed` sélectionne les entrées `Required`, puis résout
leurs prérequis. `--all` inclut également les entrées `Optional`. Nemo affiche
les actions, les sources et les limites d'installation avant de demander une
confirmation. `--yes` confirme le plan ; lorsque stdin n'est pas un terminal,
que `--no-interactive` est actif ou que `--json` est demandé, la confirmation
explicite `--yes` est nécessaire. Une installation non prise en charge par une
source automatique est rapportée comme action manuelle plutôt que remplacée
par une commande système supposée.

## Cibles et gestionnaires de paquets

Les cibles officielles des archives Nemo sont :

| Plateforme | Architecture publiée | Gestionnaire utilisé par le catalogue |
|---|---|---|
| Linux | x86_64 | APT, DNF ou Pacman selon `/etc/os-release` |
| macOS | x86_64 (Intel) et AArch64 (Apple Silicon) | Homebrew lorsqu'il est installé |
| Windows | x86_64 | WinGet lorsqu'il est installé |

Sous Linux, la sélection du gestionnaire repose sur `ID` et `ID_LIKE` dans
`/etc/os-release`, et non sur la seule présence d'un exécutable :

- familles Debian/Ubuntu (par exemple Debian, Ubuntu, Linux Mint, Pop!_OS,
  elementary OS, Zorin, Kali, Raspbian et Deepin) : APT (`apt-get`) ;
- familles Fedora/RHEL (Fedora, RHEL, CentOS, Rocky, AlmaLinux, Oracle Linux,
  Amazon Linux) : DNF ;
- familles Arch (Arch, Manjaro, EndeavourOS, Artix) : Pacman.

Sur macOS, Homebrew est détecté via `brew`. Sur Windows, WinGet est détecté via
`winget`. Si le système, l'architecture, le gestionnaire ou le paquet n'est pas
couvert par une source déclarée, Nemo conserve la détection des exécutables
déjà présents et fournit une instruction de résolution manuelle ; il ne choisit
pas arbitrairement un gestionnaire.

APT, DNF et Pacman sont invoqués directement si Nemo tourne avec les droits
administrateur, sinon via `sudo`. Homebrew et WinGet s'exécutent dans le contexte
de l'utilisateur. Une installation système peut donc demander un mot de passe
ou une élévation de privilèges.

Après installation de paquets avec WinGet, le processus courant peut ne pas
voir le nouveau `PATH`. Ouvre un nouveau terminal, puis relance la même
commande `nemo deps install --needed` ou `--all` pour reprendre l'étape qui
n'était pas encore disponible.

## Vérifications déclarées

Chaque `DependencySpec` de `DEPENDENCY_CATALOG` déclare notamment :

- `feature` : la fonctionnalité Nemo concernée ;
- `importance` : `Required`, `Optional` ou `Conditional` ;
- `verification` : la stratégie de détection adaptée (exécutable unique,
  ensemble d'exécutables, outil natif, compilateur, téléchargeur HTTP ou worker
  ASR ; les modèles sont inspectés séparément par le catalogue `nemo-asr`) ;
- `verification_args` : les arguments utilisés pour tester les exécutables
  concernés ;
- `candidates` : les sources et plateformes possibles, avec la capacité
  d'installation et les prérequis de chaque candidat.

Les vérifications spécialisées ne se réduisent pas toutes à `--version` :
Poppler exige les trois exécutables déclarés ; un compilateur est recherché
selon l'OS ; macOS tient compte des outils Xcode ; Windows vérifie les outils
C++ de Visual Studio ; whisper.cpp respecte `NEMO_WHISPER_CLI_BIN`, le binaire
voisin de Nemo et les emplacements utilisateur déclarés. Le worker faster-whisper
est contrôlé par sa version, son manifeste et son protocole. Les modèles ne sont
pas des dépendances `nemo-deps` : le catalogue `nemo-asr` vérifie leur structure
locale et compare les empreintes aux métadonnées de la révision Hugging Face
épinglée (SHA-256 pour LFS/Xet, SHA-1 Git pour les petits blobs ordinaires).

Ajouter une entrée `Required` ou `Optional` au catalogue la rend
automatiquement éligible au diagnostic `doctor`. Les outils conditionnels sont
dérivés du graphe de prérequis du candidat sélectionné. Une nouvelle variante
de `VerificationProbe` doit être prise en charge par les consommateurs : les
matches exhaustifs du CLI rendent cette évolution explicite à la compilation.
Il n'existe donc pas de liste indépendante de dépendances à mettre à jour dans
`doctor`.

## Compilation et installation de whisper.cpp

Nemo n'intègre pas whisper.cpp dans son binaire. Le catalogue référence le
projet `ggml-org/whisper.cpp` et le tag `v1.9.5`; le script empaqueté clone ou
réutilise le dépôt contrôlé, vérifie le remote et le tag, récupère les
sous-modules puis compile la cible `whisper-cli`.

| Plateforme | Prérequis de build déclarés | Remarques |
|---|---|---|
| Linux | Git, CMake, Make et compilateur C++ | Le candidat de paquet C++ varie selon APT, DNF ou Pacman |
| macOS | Git, CMake, Make et compilateur C++ | Les Xcode Command Line Tools fournissent la toolchain native ; Homebrew peut installer les paquets déclarés |
| Windows | Git, CMake et compilateur C++ | Visual Studio Build Tools avec les composants C++ x64 ; Make n'est pas un prérequis Windows |

Les utilitaires HTTP ci-dessus restent utilisés par les autres installations
cataloguées. Les téléchargements de modèles ASR suivent un contrat séparé : ils
utilisent leur propre catalogue d'artefacts épinglés et leur vérification de taille
et d'empreinte, indépendamment du mécanisme d'installation des dépendances.

## Modèles ASR et intégrité

Les modèles ne sont plus des dépendances génériques : leur identité logique et
leurs artefacts par moteur sont centralisés dans le catalogue `nemo-asr`. Les
commandes `nemo config asr model list|show|verify|download|remove` inspectent ou
gèrent ces artefacts dans le cache dédié. `nemo doctor` signale séparément la
présence structurelle du modèle par défaut ; il ne télécharge rien.

Les cinq dépôts Systran faster-whisper et les cinq poids quantifiés du dépôt
`ggerganov/whisper.cpp` sont épinglés à des révisions immuables. Au téléchargement,
Nemo résout taille et empreinte de chaque fichier requis depuis l'API de cette
révision, puis vérifie SHA-256 des objets LFS/Xet et SHA-1 Git des blobs ordinaires
avant publication atomique. `verify` reprend le contrôle en ligne ; un transfert
interrompu est reprenable et un modèle installé n'est jamais écrasé.

Le worker `nemo-faster-whisper-worker` est détecté et contrôlé par `nemo doctor`,
mais son candidat est actuellement `UserProvided` : le catalogue ne déclare ni
source GitHub Releases, ni tag, ni assets téléchargeables. `nemo deps install`
ne peut donc pas installer ce worker automatiquement. Lorsqu'un worker qualifié
est fourni à part, son chemin peut être précisé par
`NEMO_FASTER_WHISPER_WORKER_BIN`. Sa présence seule ne remplace pas le contrôle
de version, de manifeste et de protocole effectué par l'adaptateur.

Pour `whisper.cpp`, le catalogue conserve une stratégie de build/installation
du moteur séparée. La sélection du moteur ne déclenche pas le téléchargement du
modèle : demande-le explicitement avec `nemo config asr model download`, puis vérifie
que le fichier GGML installé correspond à l'ID logique sélectionné.

Les anciennes clés `transcription.model` et la variable
`NEMO_WHISPER_MODEL` ne sélectionnent plus le modèle actif. Une ancienne valeur
logique reconnue est migrée vers `asr.default_model`. Un ancien chemin arbitraire
reste disponible à titre de référence inactive dans `asr.legacy_model_reference` ;
il ne sera pas chargé. Sélectionne un ID catalogue avec
`nemo config asr model set-default`.

## Désinstallation

Les installateurs Nemo placent les scripts de support dans le répertoire de
données Nemo (`dependency-scripts`). Le désinstalleur retire ces scripts et le
cache Whisper géré par Nemo, mais ne désinstalle aucun paquet installé par APT,
DNF, Pacman, Homebrew ou WinGet. Ces outils peuvent être partagés par d'autres
applications et restent sous la responsabilité du gestionnaire système.

## Dépendances Rust et licences

Les versions des crates Rust sont centralisées dans `[workspace.dependencies]`
du `Cargo.toml` racine lorsque la dépendance est partagée ; les versions
résolues sont enregistrées dans `Cargo.lock`. Les builds publiés utilisent
`--locked`.

Le projet Nemo est distribué sous **AGPL-3.0-only**. `deny.toml` contrôle les
identifiants de licence déclarés par le graphe Cargo, y compris les dépendances
de développement et les cibles configurées. La CI exécute :

```bash
cargo deny check licenses
```

Ce contrôle ne remplace pas l'examen des licences des outils externes, des
modèles, des données de test ou des autres ressources. Les licences et conditions
d'utilisation de FFmpeg, Poppler, Tesseract, Typst, whisper.cpp, Ollama, llama.cpp,
faster-whisper, CTranslate2, PyAV et des modèles restent propres à chacun de ces
projets. Le worker et les poids ne sont pas
redistribués dans les archives Nemo actuelles. Toute future redistribution devra
inclure les notices requises, l'inventaire SBOM et les licences transitives du
bundle ; `cargo deny` ne couvre pas les dépendances Python ou les poids ASR.
