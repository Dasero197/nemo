# Dépendances externes et licences

Nemo distingue ses crates Rust des outils externes qu'il exécute. Ces outils ne
sont pas embarqués dans les archives de release : Nemo les détecte, et sait les
installer lui-même sans exécuter aucun script.

Le crate primitif `nemo-deps` (qui ne dépend d'aucun autre crate `nemo-*`) est la
source de vérité. Son catalogue compilé, `RESOURCE_CATALOG`, décrit pour chaque
ressource et chaque plateforme où la trouver, les méthodes de repli dans l'ordre
et les prérequis de chaque méthode. `nemo doctor`, `nemo deps list` et
`nemo deps tools install` consomment ce même catalogue ; `nemo-app` décide seulement
quelles ressources Nemo demande selon la configuration (moteur ASR notamment).

`nemo deps` télécharge ; `nemo config` configure. Les téléchargements sont
rangés par domaine pour ne pas mélanger des ressources de nature différente :

| Domaine | Commandes | Contenu |
|---|---|---|
| Outils | `nemo deps tools list\|install\|upgrade\|remove` | Exécutables du catalogue : FFmpeg, Poppler, moteurs ASR, Tesseract, Typst, LLM locaux et leurs prérequis |
| Modèles ASR | `nemo deps asr-models list\|show\|download\|verify\|remove` | Poids des moteurs locaux, épinglés à des révisions Hugging Face |
| Débruiteurs vocaux | `nemo deps voice-enhancement list\|install\|remove` | Modèles RNNoise et exécutable `deep-filter` (DeepFilterNet3) |

`nemo deps list` donne la vue d'ensemble des trois domaines et `nemo deps
verify` revérifie hors ligne tout ce que Nemo a installé, domaine par domaine :
les outils et les modèles à partir de leurs reçus, le VAD et les modèles RNNoise
contre les empreintes figées dans Nemo, `deep-filter` par son reçu et l'épingle
du catalogue. Un `deep-filter` du système n'est pas installé par Nemo : il n'est
pas contrôlé. Un modèle ASR complet mais jamais vérifié donne un avertissement,
sans effet sur le code de sortie, qui renvoie vers
`nemo deps asr-models verify <modèle>` (contrôle en ligne). Le code de sortie
n'est non nul que si une ressource est altérée. Dans le domaine des
débruiteurs, `install` installe ou ramène à la version épinglée et `list` donne
l'état vérifié : il n'y a ni `verify` ni `upgrade` séparés.

## Vue fonctionnelle du catalogue

| Fonctionnalité | Ressources | Nécessité |
|---|---|---|
| Audio | FFmpeg et FFprobe | Requises |
| Débruitage vocal | `deep-filter` (DeepFilterNet3) | Optionnel ; installé par `nemo deps voice-enhancement install deep-filter`, hors du plan des outils ; servi quand il est demandé (`--voice-enhancement deep-filter`) ou choisi par défaut dans `nemo config audio` |
| Extraction PDF | Poppler : `pdftotext`, `pdfimages`, `pdftoppm` | Requis |
| Reconnaissance vocale | Worker faster-whisper ou `whisper-cli` selon le moteur ASR configuré | Le moteur configuré est requis ; l'autre reste optionnel |
| Modèles de transcription | Catalogue `nemo-asr` (`tiny` à `large-v3`) | Gérés par `nemo deps asr-models`, stockés dans le magasin de ressources ; le modèle par défaut se choisit avec `nemo config asr local set-model` |
| OCR | Tesseract | Optionnel |
| Export PDF | Typst | Optionnel |
| LLM local | Ollama et llama.cpp | Optionnels ; paquet quand le système en fournit un, sinon guide |
| Compilation de whisper.cpp | CMake, compilateur C++, Make | Prérequis : présentés seulement si une compilation est nécessaire |
| Gestion des paquets | APT, DNF, Pacman, Homebrew, WinGet | Prérequis : présentés seulement si un paquet passe par eux |

`Required`, `Optional` et `Conditional` décrivent le contrat technique : une
ressource requise l'est pour sa fonctionnalité (Nemo reste utilisable sans
Tesseract si l'OCR ne sert pas). Un prérequis n'est jamais une racine : il
n'apparaît que lorsqu'une méthode retenue en a besoin.

## Sources d'installation

Chaque ressource déclare des candidats dans l'ordre de préférence. Un candidat
associe une cible (système, architecture, ABI), une source et ses prérequis :

| Source | Principe | Intégrité |
|---|---|---|
| Paquet système | APT, DNF, Pacman, Homebrew ou WinGet ; le gestionnaire est lui-même une ressource prérequise | Celle du gestionnaire |
| Release GitHub | Asset choisi de façon déterministe dans une release (tag épinglé ou dernière release) | Empreinte lue sur GitHub au moment de l'installation (champ `digest` de l'asset et fichier de sommes publié, qui doivent concorder quand les deux existent) ; sans empreinte, l'installation est refusée |
| Téléchargement direct | URL et version fixes | SHA-256 épinglé dans le catalogue, obligatoire |
| Compilation | Archive de sources épinglée à un commit exact, sans Git, puis étapes de build déclarées (programme et arguments, jamais de shell) | SHA-256 de l'archive épinglé dans le catalogue |
| Installation guidée | Message et lien | Action humaine |

Les choix actuels :

| Ressource | Ordre des méthodes |
|---|---|
| FFmpeg / FFprobe | Paquet (APT `ffmpeg`, DNF `ffmpeg-free`, Pacman, Homebrew, WinGet `Gyan.FFmpeg`), sinon guide |
| deep-filter | Téléchargement direct de la release `Rikorose/DeepFilterNet` `v0.5.6`, SHA-256 épinglé par cible (ces assets n'ont pas d'empreinte GitHub) : binaire musl statique sous Linux x86_64, glibc sous Linux ARM64, macOS Intel et Apple Silicon, Windows x86_64 ; sinon guide. Version minimale **0.5.6**. Besoin d'environ 0,8 Go libres par heure d'audio mono dans le dossier de travail (vérifié avant de commencer) ; délai de l'étape : le plus grand de `audio.normalization_timeout_seconds` et de la durée × `audio.deep_filter_timeout_realtime_factor` (borne prudente, non mesurée), plafonné à 24 h. Variable d'override `NEMO_DEEP_FILTER_BIN`. La copie installée par Nemo est revérifiée (version et SHA-256 épinglés) à chaque usage ; un exécutable du système ou de l'override est accepté mais « non épinglé », et `install deep-filter --managed` installe la copie épinglée. Après publication, un test de fonctionnement (une seconde de silence à 48 kHz traitée par `deep-filter`, sortie relue par FFprobe) précède le retrait de la version précédente ; s'il échoue, l'installation est annulée et l'ancienne version revient (ignoré sans FFmpeg, signalé par `smoke_test`) |
| Poppler | Paquet (`poppler-utils`, `poppler`, WinGet `oschwartz10612.Poppler`), sinon guide |
| Tesseract | Moteur et langues `fra` et `eng` ensemble : APT `tesseract-ocr` `tesseract-ocr-eng` `tesseract-ocr-fra`, DNF `tesseract` `tesseract-langpack-eng` `tesseract-langpack-fra`, Pacman `tesseract` `tesseract-data-eng` `tesseract-data-fra`, Homebrew `tesseract` `tesseract-lang`, WinGet `tesseract-ocr.tesseract` ; sinon guide |
| Typst | Gestionnaire de paquets d'abord (Pacman, Homebrew sur Apple Silicon, WinGet) ; sinon release GitHub `typst/typst` `v0.15.1` (archives musl sous Linux ; x86_64 et ARM64 sous Windows). Version minimale **0.14.0** : un Typst plus ancien est signalé comme inutilisable (diagnostic `Unhealthy`) et `nemo deps tools install` installe la release |
| Worker faster-whisper | Dernière release de `Dasero197/nemo_faster_whisper_worker` (Linux glibc x86_64, macOS Intel et Apple Silicon, Windows x86_64) ; le worker garantit lui-même sa compatibilité avec le protocole demandé par Nemo |
| whisper-cli | Homebrew `whisper.cpp`, Pacman `whisper-cpp` ; sinon compilation de whisper.cpp `v1.9.6` (commit `96ec4d98…`) avec CMake, binaire statique sorti dans `out/` quel que soit le générateur ; sinon guide |
| Ollama | Pacman `ollama`, Homebrew `ollama`, WinGet `Ollama.Ollama` ; sinon guide officiel |
| llama.cpp | DNF et Pacman `llama-cpp`, Homebrew `llama.cpp`, WinGet `ggml.llamacpp` ; sinon guide |
| CMake, compilateur C++, Make | Paquets système ; Xcode Command Line Tools et Visual Studio Build Tools sont guidés |

Les commandes des gestionnaires ne posent jamais de question et ne mettent
jamais à niveau un paquet déjà installé :

- APT : `sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-upgrade …`
  (`sudo` efface l'environnement, d'où `env`).
- DNF : `sudo dnf install -y …`.
- Pacman : `sudo pacman -S --needed --noconfirm …`, jamais `-Sy` (Arch ne
  prend pas en charge les mises à jour partielles). Si un téléchargement
  échoue parce que la base locale est périmée, Nemo indique de lancer
  `sudo pacman -Syu`.
- Homebrew : `brew install …` avec `HOMEBREW_NO_INSTALL_UPGRADE=1`.
- WinGet : `winget install --id … --exact --source winget --silent
  --accept-source-agreements --accept-package-agreements
  --disable-interactivity --no-upgrade`, un identifiant à la fois.

Limites connues des paquets :

- Homebrew ne publie plus de binaires précompilés pour les Mac Intel ni pour
  macOS 14 et antérieur : `brew install` y compile depuis les sources, ce qui
  exige les Xcode Command Line Tools et peut être long (FFmpeg notamment).
  Pour Typst, Nemo installe directement la release officielle sur Mac Intel.
- Sous Windows, l'installeur de Tesseract s'installe pour toute la machine
  (demande UAC) dans `%ProgramFiles%\Tesseract-OCR` sans toucher au `PATH` :
  Nemo l'y trouve et l'appelle par ce chemin. Il n'installe le français que si
  Windows est en français ; sinon, ajoute la langue depuis l'installeur.
- Les paquets portables de WinGet (FFmpeg, Typst, CMake, Poppler, llama.cpp)
  et Ollama ajoutent leur commande au `PATH` : elle n'est visible que dans un
  nouveau terminal, ce que Nemo signale.
- Les paquets système suivent la version de la distribution, pas celle
  épinglée par Nemo ; seule la version minimale (Typst) est contrôlée.

Pourquoi une version minimale pour Typst : Nemo appelle `typst compile` avec
`--package-path` et `--package-cache-path` et ses modèles utilisent
`par(spacing: …)`, qui n'existent qu'à partir de Typst 0.12. Les modèles PDF
de Nemo ont été compilés et vérifiés avec Typst 0.14.0, 0.14.2, 0.15.0 et
0.15.1 ; les versions 0.12 et 0.13 n'ont pas été testées, d'où le minimum
0.14.0. Les autres ressources n'ont pas de minimum : toute version récente
fournit les options utilisées par Nemo.

## Résolution et exécution

`nemo deps tools install` construit d'abord un plan, sans rien exécuter :

1. chaque ressource demandée est inspectée (override, version gérée par Nemo,
   binaire voisin, `~/.local/bin`, `PATH`, avec la sonde déclarée et, pour le
   worker, le contrôle de son protocole) ;
2. les candidats sont évalués dans l'ordre : cible incompatible, gestionnaire
   d'une autre distribution (APT sur Fedora, par exemple), prérequis non
   installables ;
3. le premier candidat utilisable est retenu, les suivants deviennent ses
   replis ; les prérequis sont ordonnés avant ce qui en dépend.

À l'exécution, une erreur réseau temporaire est retentée (deux tentatives,
délai croissant, `Retry-After` respecté). Si une méthode échoue, Nemo essaie le
repli suivant ; il redemande confirmation si ce repli exige de nouveaux droits
ou l'installation de nouveaux prérequis, sauf avec `--yes`. Une empreinte
incorrecte, une archive dangereuse, un refus de droits ou une annulation
arrêtent tout, sans repli ; l'installation manuelle prévue au catalogue est
alors rappelée dans le message.

Les téléchargements n'acceptent que HTTPS (redirections comprises) et sont
vérifiés avant publication ; un transfert interrompu reprend depuis son
`.partial` si l'URL, l'empreinte et la taille n'ont pas changé. Un serveur qui
n'envoie plus rien pendant 30 secondes est coupé, puis le transfert est
retenté. Les archives
(`tar`, `tar.gz`, `tar.xz`, `zip`) sont extraites dans le processus Nemo, sans
outil externe : chemins absolus, `..` et liens sortant de la racine sont
refusés, rien n'est écrasé, et la taille et le nombre d'entrées sont bornés.

## Magasin de ressources

Ce que Nemo télécharge ou compile est installé dans le magasin de ressources,
sous le répertoire de données de Nemo (sous Windows, dans les données locales
`%LOCALAPPDATA%\Nemo\Nemo\data`, jamais dans le profil itinérant) :

```text
<données Nemo>/resources/<ressource>/<version>/      contenu installé + .nemo-receipt.json
                                                    (<ressource> : identifiant du catalogue, par exemple
                                                    nemo_faster_whisper_worker ou whisper_cli)
<données Nemo>/resources/<ressource>/current.json    version courante
<données Nemo>/resources/asr-models/<moteur>/<modèle>/<révision>/
<données Nemo>/resources/asr-models/whisper.cpp/silero-vad/<révision>/
```

Chaque version est préparée dans un dossier temporaire voisin, contrôlée (le
point d'entrée doit répondre à sa sonde, et le worker à son contrôle de
protocole), puis publiée par renommage atomique avec un reçu qui liste chaque
fichier et son SHA-256. Elle est contrôlée une seconde fois à son emplacement
final ; la version précédente n'est retirée qu'après ce contrôle, et redevient
courante s'il échoue. `nemo deps verify` relit ces reçus ;
`nemo deps tools remove <ressource>` supprime une ressource du magasin. Nemo ne
désinstalle jamais un paquet système.

Les exécutables du magasin sont trouvés directement par Nemo : il n'est pas
nécessaire de modifier `PATH`. Les variables `NEMO_FASTER_WHISPER_WORKER_BIN`
et `NEMO_WHISPER_CLI_BIN` restent prioritaires sur toute autre source.

## Bibliothèques natives nécessaires au démarrage sous Linux

Les bibliothèques qui doivent être chargées par le linker ELF avant l'entrée dans
`main` ne peuvent pas être réparées par `nemo doctor` ou `nemo deps` : le processus
Nemo ne démarre pas tant qu'elles sont absentes. Elles sont donc des prérequis du
binaire et doivent être vérifiées avant son lancement, séparément des outils
externes gérés par `RESOURCE_CATALOG`. Le script `scripts/install.sh` exécute
`ldd` sur le binaire téléchargé avant de l'installer et refuse de poursuivre si
une bibliothèque partagée manque ; `nemo doctor` ne peut pas remplacer ce contrôle
car il ne peut pas démarrer dans ce cas.

Les releases Linux actuelles ont une dépendance native :

| Bibliothèque | Origine dans Nemo | Ubuntu 24.04 | Fedora | Arch Linux |
|---|---|---|---|---|
| `libasound.so.2` | Backend ALSA de CPAL (`nemo-media`) | `libasound2t64` | `alsa-lib` | `alsa-lib` |

Elle est fréquemment présente sur les installations de bureau, mais n'est pas
garantie sur les installations serveur/minimales ni dans les conteneurs.
Le trousseau système ne demande aucune bibliothèque : Nemo parle directement au
service de secrets par D-Bus. Seul l'accès effectif aux clés demande une session
D-Bus et un service de secrets actif et déverrouillé (GNOME Keyring, KWallet).

Commandes de réparation pour les systèmes minimaux :

```bash
# Ubuntu 24.04
sudo apt update && sudo apt install -y libasound2t64

# Ubuntu 22.04 et versions antérieures (sans paquet ALSA t64)
sudo apt update && sudo apt install -y libasound2

# Fedora
sudo dnf install -y alsa-lib

# Arch Linux
sudo pacman -Syu --needed alsa-lib
```

Pour afficher l'ensemble des bibliothèques ELF manquantes sur une installation :

```bash
ldd "$HOME/.local/bin/nemo" | grep 'not found' || true
```

Cette liste concerne les dépendances de chargement connues de la release ; elle
ne remplace pas une vérification `ldd` après évolution du graphe de dépendances
Rust ou du packaging natif. Les conteneurs du laboratoire incluent cette
bibliothèque pour permettre de tester le CLI et `nemo-deps` sans être bloqués
avant le démarrage.

## Commandes utilisateur

```bash
# Diagnostic en lecture seule : vault et ressources externes
nemo doctor

# Ressources, état, méthode retenue et replis sur cette machine
nemo deps list

# Installer les ressources requises manquantes et leurs prérequis
nemo deps tools install --needed

# Inclure également les ressources optionnelles
nemo deps tools install --all

# Revérifier les fichiers installés par Nemo, en retirer un ou tous
nemo deps verify
nemo deps tools remove typst
nemo deps tools remove --all

# Installer les nouvelles versions des outils installés par Nemo
nemo deps tools upgrade
nemo deps tools upgrade nemo_faster_whisper_worker

# Modèles ASR et débruiteurs vocaux
nemo deps asr-models list
nemo deps asr-models download small
nemo deps voice-enhancement list
nemo deps voice-enhancement install rnnoise
nemo deps voice-enhancement remove deep-filter

# Nettoyage des versions gérées périmées (aperçu par défaut, --yes pour appliquer)
nemo deps prune
```

Les anciennes formes `nemo deps install|remove|upgrade` restent reconnues et
échouent en nommant `nemo deps tools …`.

`nemo deps tools upgrade` compare, pour chaque outil du magasin, la version
installée à celle que le catalogue installerait aujourd'hui : dernière release
pour le worker faster-whisper, version épinglée pour Typst et whisper.cpp (qui
change avec les versions de Nemo). Une version différente est téléchargée,
vérifiée puis publiée ; l'ancienne n'est retirée qu'après ce contrôle. Les
paquets du système ne sont ni mis à jour ni désinstallés par Nemo : leur
gestionnaire (apt, dnf, pacman, brew, winget) s'en charge.

`nemo doctor` ne modifie jamais l'environnement et ne télécharge rien. Quand
Tesseract est présent, il vérifie aussi avec `tesseract --list-langs` que les
langues OCR configurées (`extract.ocr_languages`, `fra+eng` par défaut) sont
installées, et indique sinon le paquet de langue à ajouter (Tesseract ne lit
une langue que si ses données `<langue>.traineddata` sont présentes). Il vérifie
les ressources externes même avant l'initialisation du premier vault ; lorsqu'un
vault est configuré et ouvrable, il ajoute les contrôles applicatifs (droits
d'écriture, espace disque, intégrité SQLite, clés étrangères, FTS5 et
migrations). Pour une ressource absente, il indique la méthode qui serait
retenue et la commande à lancer ; un prérequis absent n'est signalé que
lorsqu'il est nécessaire à cette méthode.

`nemo deps tools install` affiche le plan avant de demander confirmation. `--yes`
confirme le plan et les replis ; lorsque l'entrée ou la sortie standard n'est
pas un terminal, que `--no-interactive` est actif ou que `--json` est demandé,
`--yes` est nécessaire. La progression et la sortie des outils lancés (apt, brew, cmake…)
s'affichent sur la sortie d'erreur ; la sortie standard ne contient que le
résultat. Avec `--json`, c'est un seul document : le plan (`steps`, `manual`)
et, si l'installation a eu lieu, son rapport (`report`).

`nemo deps tools remove` montre ce qu'il va supprimer et demande confirmation, ou
`--yes`. `nemo deps verify` indique pour chaque ressource altérée la commande
qui la remplace.

## Cibles et gestionnaires de paquets

Une cible est un système, une architecture et une ABI (`gnu`, `musl`, `msvc`,
`darwin`). Les archives Nemo officielles visent :

| Plateforme | Architecture publiée | Gestionnaire |
|---|---|---|
| Linux (glibc) | x86_64 | APT, DNF ou Pacman selon `/etc/os-release` |
| macOS | x86_64 (Intel) et AArch64 (Apple Silicon) | Homebrew s'il est installé |
| Windows | x86_64 | WinGet s'il est installé |

Sous Linux, le gestionnaire de la distribution est déduit de `ID` et `ID_LIKE`
dans `/etc/os-release` (familles Debian/Ubuntu : APT ; Fedora/RHEL : DNF ;
Arch : Pacman), et doit aussi répondre à `--version`. Un paquet prévu pour un
autre gestionnaire est marqué non applicable plutôt que tenté.

APT, DNF et Pacman sont appelés directement si Nemo tourne en administrateur,
sinon via `sudo`, dont les droits sont demandés avant la commande : un refus
arrête l'installation au lieu de passer à une autre méthode ; Homebrew et WinGet s'exécutent en tant qu'utilisateur. WinGet
met à jour le `PATH` système : un outil qu'il vient d'installer n'est visible
que dans un nouveau terminal, ce que Nemo signale.

## Modèles ASR

L'identité logique des modèles et leurs artefacts par moteur restent dans le
catalogue `nemo-asr`. Les commandes `nemo deps asr-models
list|show|verify|download|remove` les gèrent ; leurs fichiers sont des
ressources du magasin (`resources/asr-models`), téléchargés et publiés avec les
mêmes primitives que les autres ressources.

Le catalogue décrit aussi les artefacts qu'un moteur partage entre ses modèles :
aujourd'hui `silero-vad`, le modèle Silero VAD que whisper.cpp lit à part
(`ggml-org/whisper-vad`, `ggml-silero-v6.2.0.bin`, licence MIT, révision, taille
et SHA-256 figés dans Nemo). Les mêmes commandes le gèrent
(`nemo deps asr-models show|download|verify|remove silero-vad`) ; il est installé
avec chaque modèle whisper.cpp et retiré avec le dernier. Contrairement à un
modèle, qui n'est jamais remplacé en place parce qu'il a pu être copié à la main,
un artefact altéré est réparé par `download` : la même révision est téléchargée,
vérifiée, puis publiée à la place de la copie abîmée. La réparation attend la fin
des transcriptions qui s'en servent. `nemo deps verify` donne cette commande
pour un artefact altéré. `nemo deps list`
l'affiche dès que whisper.cpp est le moteur local préféré ou qu'un de ses
modèles est installé.

Les cinq dépôts Systran faster-whisper et les cinq poids quantifiés du dépôt
`ggerganov/whisper.cpp` sont épinglés à des révisions immuables. Au
téléchargement, Nemo lit la taille et l'empreinte de chaque fichier requis dans
l'API de cette révision, puis vérifie le SHA-256 des objets LFS/Xet et le SHA-1
Git des petits blobs avant publication atomique. `verify` refait ce contrôle en
ligne ; un transfert interrompu reprend, et un modèle installé n'est jamais
écrasé.

Les modèles téléchargés par une version antérieure dans le cache
(`<cache Nemo>/models/asr`) sont déplacés une fois vers le magasin à leur première
utilisation par cette version. Si ce déplacement est impossible (volumes différents), Nemo
l'indique et l'ancien dossier reste intact.

## Modèles RNNoise

Les modèles du filtre `arnndn` de FFmpeg ne sont pas dans le catalogue : ils
appartiennent à `nemo-media`, qui les épingle (voir « Exception pour les
modèles » dans [architecture.md](./architecture.md)). `nemo deps voice-enhancement`
les installe, les vérifie et les retire.

| Élément | Valeur |
|---|---|
| Source | `richardpl/arnndn-models@0fda24c46d78f0207d820bb970fbe85c1971b39c` (commit immuable) |
| Fichiers | `std.rnnn`, `sh.rnnn`, `bd.rnnn`, `cb.rnnn`, `lq.rnnn`, `mp.rnnn`, épinglés par taille et SHA-256 |
| Emplacement | `<ressources>/audio-models/rnnoise/<révision>/`, avec le reçu du magasin et un `NOTICE.txt` |
| Commandes | `nemo deps voice-enhancement install rnnoise`, `nemo deps voice-enhancement list` |

Origine de chaque fichier, d'après le README du dépôt à ce commit
([lien](https://raw.githubusercontent.com/richardpl/arnndn-models/0fda24c46d78f0207d820bb970fbe85c1971b39c/README.md)) :

| Fichier | Origine | Licence |
|---|---|---|
| `std.rnnn` | « originally bundled with Xiph RNNoise implementation » ([xiph/rnnoise](https://github.com/xiph/rnnoise)) | à confirmer : le dépôt `arnndn-models` ne contient ni licence ni mention de copyright à ce commit ; le fichier `COPYING` de `xiph/rnnoise` (branche `main`) est un texte de redistribution à trois conditions, sans nom de licence |
| `sh.rnnn`, `bd.rnnn`, `cb.rnnn`, `lq.rnnn`, `mp.rnnn` | « created by Gregor Richards » ([GregorR/rnnoise-models](https://github.com/GregorR/rnnoise-models)), sans détail par fichier | à confirmer : le README de `GregorR/rnnoise-models` (branche `master`) écrit « With the exception of the tools/ directory and this file, none of this work is creative and thus none of it is subject to copyright. » ; c'est une déclaration, pas une licence, et aucun fichier de licence n'y figure |

Les liens vers `xiph/rnnoise` et `GregorR/rnnoise-models` suivent la branche par
défaut : aucun commit n'est épinglé pour eux dans Nemo. `NOTICE.txt` ne reprend
que cette provenance et ces liens, jamais une licence écrite par Nemo ; les
modèles ne sont pas redistribués dans les archives Nemo.

### DeepFilterNet

L'exécutable `deep-filter` (DeepFilterNet 0.5.6, dépôt
[Rikorose/DeepFilterNet](https://github.com/Rikorose/DeepFilterNet/tree/v0.5.6),
tag `v0.5.6`) embarque les poids de DeepFilterNet3. Le README de ce tag
déclare son code sous double licence MIT ou Apache-2.0, au choix
(`LICENSE-MIT`, `LICENSE-APACHE`). Licence des poids DeepFilterNet3 : à
confirmer ; ce README ne traite que du code et le dossier `models` du tag ne
montre aucune condition d'utilisation. L'exécutable est téléchargé à la demande
et n'est pas redistribué dans les archives Nemo ; une copie gérée n'a pas de
fichier de licence à côté d'elle.

## Désinstallation

Le désinstalleur retire le magasin de ressources (exécutables et modèles
installés par Nemo) ainsi que les emplacements des versions antérieures
(`runtime`, `dependency-scripts`), mais ne désinstalle aucun paquet installé
par APT, DNF, Pacman, Homebrew ou WinGet : ces outils peuvent servir à d'autres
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
faster-whisper, CTranslate2, PyAV, DeepFilterNet (exécutable `deep-filter` et
poids DeepFilterNet3 qu'il embarque), des modèles RNNoise et des autres modèles
restent propres à chacun de ces projets ; voir « Modèles RNNoise » plus haut.
`deep-filter` et les modèles RNNoise sont téléchargés à la demande, jamais
redistribués dans les archives Nemo. Le worker et les poids ne sont pas
redistribués dans les archives Nemo actuelles. Toute future redistribution devra
inclure les notices requises, l'inventaire SBOM et les licences transitives du
bundle ; `cargo deny` ne couvre pas les dépendances Python ou les poids ASR.
