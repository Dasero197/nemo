# Nemo dependency lab (Docker Compose)

Ce laboratoire permet de tester l'installation de Nemo et son catalogue de
pré-requis sur trois distributions Linux dans des conteneurs indépendants :

- Ubuntu 24.04 LTS (`ubuntu:24.04`, APT) ;
- Fedora stable (`fedora:latest`, DNF) ;
- Arch Linux rolling (`archlinux:latest`, Pacman).

Il est volontairement minimal, mais pas au point d'empêcher le binaire Nemo de
démarrer. Les images incluent les bibliothèques natives runtime obligatoires
du binaire Linux (`libasound` et `libdbus`). Elles installent aussi les outils
de bootstrap nécessaires pour télécharger Nemo et administrer le conteneur.

En revanche, elles ne préinstallent pas les dépendances fonctionnelles que
`nemo-deps` doit détecter ou proposer : Git, CMake, Make, compilateur C/C++,
FFmpeg, Poppler, Tesseract, Typst, Ollama, whisper.cpp ou le modèle Whisper.
Cette séparation permet de tester le gestionnaire de dépendances sans confondre
les outils optionnels avec les bibliothèques nécessaires au chargement du
binaire lui-même.

## Prérequis hôte

- Docker Engine ou Docker Desktop ;
- Docker Compose v2 (`docker compose`) ;
- accès Internet pour télécharger les images et les paquets.

Aucun port n'est publié et aucun dossier de l'hôte n'est monté dans les
conteneurs. Les installations et modifications restent donc dans le conteneur.

## Trois modes de travail

### 1. Test réellement jetable (recommandé pour tester une installation fraîche)

Depuis la racine du dépôt Nemo :

```bash
./scripts/dependency-lab.sh fresh ubuntu
./scripts/dependency-lab.sh fresh fedora
./scripts/dependency-lab.sh fresh arch
```

Chaque commande construit l'image si nécessaire, crée un nouveau conteneur,
ouvre un terminal interactif puis supprime le conteneur à la sortie (`exit`).
Les paquets installés pendant le test ne sont pas conservés.

Tu peux aussi lancer une commande non interactive :

```bash
./scripts/dependency-lab.sh fresh ubuntu -- cat /etc/os-release
```

### 2. Environnements persistants

Démarrer un ou plusieurs conteneurs :

```bash
./scripts/dependency-lab.sh start ubuntu fedora arch
```

Ouvrir un terminal dans l'un d'eux :

```bash
./scripts/dependency-lab.sh shell ubuntu
./scripts/dependency-lab.sh shell fedora
./scripts/dependency-lab.sh shell arch
```

Les paquets installés restent présents lorsque le conteneur est arrêté puis
redémarré. Pour remettre une distribution à zéro :

```bash
./scripts/dependency-lab.sh reset ubuntu
```

Arrêter et supprimer les conteneurs persistants :

```bash
./scripts/dependency-lab.sh stop
```

Supprimer aussi les images construites par ce laboratoire :

```bash
./scripts/dependency-lab.sh clean
```

Pour télécharger les images de base les plus récentes et reconstruire sans
cache les images de test :

```bash
./scripts/dependency-lab.sh rebuild
```

### 3. Build local préinstallé (pour tester le code du dépôt)

Ce mode est destiné au développement de `nemo-deps`. Il compile une seule fois
le code actuellement présent dans le dépôt, puis installe ce même build dans
des conteneurs Ubuntu, Fedora et Arch neufs. Il ne télécharge pas la release
GitHub et ne nécessite pas Rust dans les conteneurs de test.

Depuis la racine du dépôt :

```bash
./scripts/dependency-lab.sh local
```

Cette commande enchaîne la compilation du binaire dans un builder Ubuntu 24.04
(linux/amd64), la création du bundle local, puis le démarrage des trois
conteneurs isolés avec Nemo déjà installé pour l'utilisateur nemo-test.
Les modifications locales, même non commitées, sont incluses dans le build.

Pour séparer les étapes :

```bash
# Compiler une fois et créer le bundle
./scripts/dependency-lab.sh local-build

# Créer les conteneurs locaux depuis ce bundle
./scripts/dependency-lab.sh local-start ubuntu fedora arch

# Ouvrir les terminaux dans trois fenêtres distinctes
./scripts/dependency-lab.sh local-shell ubuntu
./scripts/dependency-lab.sh local-shell fedora
./scripts/dependency-lab.sh local-shell arch
```

Le build est conservé dans target/dependency-lab/local-build/ avec son
archive et sa somme SHA-256. local-start réutilise ce bundle et ne compile
pas. Après une modification du code ou des ressources embarquées, relancer
local-build, puis local-start pour recréer les environnements avec le
nouveau binaire.

Les conteneurs local-* sont distincts des conteneurs persistants start /
shell. Ils démarrent à partir des images propres du laboratoire : Nemo est
préinstallé, mais les dépendances fonctionnelles (Git, CMake, Make, compilateurs,
FFmpeg, Poppler, Tesseract, Typst, Ollama, whisper.cpp et modèle Whisper)
restent absentes pour tester leur détection et leur installation.

Les bibliothèques runtime nécessaires au démarrage de Nemo (ALSA et D-Bus)
sont présentes dans les images de test.

Consulter l'état du bundle et des conteneurs, arrêter les conteneurs sans
supprimer le build, ou tout nettoyer :

```bash
./scripts/dependency-lab.sh local-status
./scripts/dependency-lab.sh local-stop
./scripts/dependency-lab.sh local-start
./scripts/dependency-lab.sh local-clean
```

`local-stop` supprime les conteneurs mais conserve le bundle et les caches
Cargo/Rustup. local-clean supprime aussi le bundle local ; les caches de
compilation restent conservés.

Pour les détails du builder, du bundle, de la vérification SHA-256 et des
limites de compatibilité, voir le
guide détaillé du mode Local Build.


## Composition des images

Chaque image utilise un utilisateur non privilégié `nemo-test` avec `sudo`.
Le mot de passe de cet utilisateur est `nemo-test` (mot de passe de laboratoire
uniquement, à ne jamais réutiliser sur une vraie machine).

| Distribution | Outils de bootstrap ajoutés | Gestionnaire testé |
|---|---|---|
| Ubuntu 24.04 | outils de bootstrap + `libasound2t64`, `libdbus-1-3` | APT |
| Fedora | outils de bootstrap + `alsa-lib`, `dbus-libs` | DNF |
| Arch | outils de bootstrap + `alsa-lib`, `dbus` | Pacman |

`git`, `cmake`, `make`, les compilateurs, `pkg-config`, les outils multimédias
et les outils PDF/OCR sont volontairement absents. Cela permet de vérifier que
le catalogue Nemo les détecte et propose les bons paquets/prérequis.

## Parcours de test conseillé

Dans chaque conteneur :

1. Confirmer la distribution et l'utilisateur :

   ```bash
   cat /etc/os-release
   id
   command -v git cmake make c++ ffmpeg pdftotext tesseract typst ollama whisper-cli || true
   ```

   Les commandes Nemo-managed doivent normalement être absentes au départ.

2. Installer la release publique :

   ```bash
   curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
   ```

   `~/.local/bin` est déjà dans le `PATH` du conteneur. Pour vérifier que le
   fichier a été posé même si le lanceur signale une bibliothèque manquante :

   ```bash
   ls -l "$HOME/.local/bin/nemo"
   ldd "$HOME/.local/bin/nemo" | grep 'not found' || true
   ```

3. Lancer `nemo doctor`, `nemo deps list`, puis essayer le plan d'installation
   et `nemo deps tools install --needed`. Examiner particulièrement le choix APT/DNF/
   Pacman, les prérequis conditionnels et les erreurs de permissions.

4. Vérifier après installation que les outils sont disponibles et que `nemo
   doctor` reflète leur état réel.

## Bibliothèques natives runtime de Nemo

Les images installent les bibliothèques dont le binaire Linux publié a besoin
pour être chargé :

- `libasound.so.2`, fournie par `libasound2t64` (Ubuntu 24.04), `alsa-lib`
  (Fedora et Arch) ; elle est utilisée par le backend ALSA de CPAL ;
- `libdbus-1.so.3`, fournie par `libdbus-1-3` (Ubuntu), `dbus-libs` (Fedora)
  ou `dbus` (Arch) ; elle est liée au backend Secret Service du trousseau
  système utilisé par `keyring`.

Ces paquets sont des prérequis du binaire lui-même, pas des outils optionnels
que `nemo-deps` doit installer. Ils sont donc présents dès la construction des
images, afin que les tests puissent atteindre le CLI, `nemo doctor` et
`nemo deps`. Les outils de fonctionnalités (FFmpeg, Poppler, CMake, compilateur,
Tesseract, Typst, Ollama, whisper.cpp et modèle Whisper) restent absents au
premier démarrage.

Les images n'incluent toutefois pas de périphérique audio ni de session D-Bus
utilisateur. Elles permettent de valider le chargement du binaire et les
commandes de gestion des dépendances, mais pas une capture audio réelle ni
l'accès effectif à un trousseau de bureau. Ces scénarios demandent une VM ou
une session Linux native.

## Limites des conteneurs

Ces environnements testent les gestionnaires de paquets, les scripts shell, la
résolution Linux, les permissions et les bibliothèques partagées. Ils ne sont
pas des VM de bureau complètes :

- pas de systemd ni de session utilisateur complète ;
- pas de périphérique audio/micro réel ;
- pas de GPU, accélération matérielle ou environnement graphique ;
- certains services installés (par exemple Ollama) ne peuvent pas être validés
  comme sur une machine hôte complète.

Les tests de capture audio, de services systemd, de GPU et de session graphique
doivent rester des validations sur VM ou machine native. Les conteneurs ne
remplacent pas non plus la CI native macOS et Windows.
