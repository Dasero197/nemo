# Installation, mise à jour et désinstallation

Le [README](../README.md) donne l'installation en une commande. Cette page détaille
les prérequis, les autres façons d'installer, la mise à jour et la désinstallation.

## Installer Nemo

### Option A — Installation depuis une release (Linux / macOS)

Télécharge et installe le dernier binaire publié depuis GitHub Releases. Le script vérifie la somme SHA-256 avant installation :

```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```
Le script détecte l'OS et l'architecture, installe ou met à jour Nemo dans `~/.local/bin` et ajoute ce dossier aux fichiers de démarrage des shells connus. Ouvre un nouveau terminal après installation. Une release publiée est nécessaire.

**Options :**

```bash
# Installer une version spécifique
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash -s -- --version v0.5.2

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

La mise à jour manuelle via script reste disponible :
```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/install.sh | bash
```
Sur Windows, relance la commande PowerShell de l'option A pour installer la dernière version.

### Licences des polices

Le binaire embarque les polices Inter (SIL OFL 1.1) et DejaVu (licence
Bitstream Vera) utilisées par les PDF. L'installateur copie leurs textes de
licence dans le dossier `font-licenses`, à côté de `defaults.json` :
`~/.local/share/nemo/font-licenses` sous Linux,
`~/Library/Application Support/org.Nemo.Nemo/font-licenses` sous macOS,
`%APPDATA%\Nemo\Nemo\data\font-licenses` sous Windows. La désinstallation
les retire avec `defaults.json`.

### Désinstallation complète (vaults préservés)

Linux et macOS :

```bash
curl -sSfL https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/uninstall.sh | bash
```

Windows PowerShell :

```powershell
irm https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/uninstall.ps1 | iex
```

Le désinstalleur retire le binaire, les préférences, les profils fournisseurs et leurs clés du trousseau système, les jeux de transcription, l'état de l'accueil, les logs hors vault, les données IA hors vault (suivi d'usage, état des exécutions), les caches Nemo et les ajouts Nemo au `PATH`. Il préserve le vault par défaut ainsi que tout vault situé ailleurs, y compris le dossier `ai` d'un vault. Les dépendances système partagées (FFmpeg, Poppler, Tesseract, Typst, Ollama, etc.) ne sont pas désinstallées. Les emplacements personnalisés définis par `NEMO_LOG_DIR`, `NEMO_WHISPER_CPP_SOURCE` ou `NEMO_WHISPER_CLI_BIN` en dehors des répertoires Nemo standard ne sont pas supprimés automatiquement. Si tu utilises des chemins XDG personnalisés (sous Linux, macOS ou Windows), relance le désinstalleur avec les mêmes variables `XDG_CONFIG_HOME`, `XDG_DATA_HOME` et `XDG_CACHE_HOME` qu'à l'installation. Les clés fournisseurs que Nemo a rangées dans le trousseau système sont listées puis retirées avant toute suppression. Si le binaire Nemo manque ou si une clé ne peut pas être retirée (trousseau verrouillé, par exemple), le désinstalleur s'arrête sans rien supprimer : une fois Nemo parti, plus rien ne pourrait retirer ces clés. Pour les laisser dans le trousseau, passe `--keep-credentials` (`-KeepCredentials` sous Windows) : le désinstalleur les liste et rappelle à la fin qu'elles y restent. Sur Linux/macOS, `--dry-run` prévisualise les suppressions et les clés concernées, et `--yes` évite la confirmation interactive ; sous Windows, utilise `-DryRun` et `-Yes`. Pour passer une option au script lancé par `curl`, écris `… | bash -s -- --dry-run`.

Sous Windows, `irm … | iex` ne transmet aucune option au script. Pour en passer, exécute le script comme un bloc :

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Dasero197/nemo/main/scripts/uninstall.ps1))) -KeepCredentials -DryRun
```

ou télécharge `uninstall.ps1`, lis-le, puis lance `.\uninstall.ps1 -KeepCredentials -DryRun`.

---

## Prérequis

| Composant | Rôle | Importance |
|-----------|------|------------|
| Système | Linux x86_64, macOS x86_64/Apple Silicon, Windows x86_64 pour les releases officielles | Cibles publiées |
| [FFmpeg](https://ffmpeg.org/) et FFprobe | Inspection, lecture, normalisation et traitements audio | Requis pour les fonctions audio concernées |
| Worker faster-whisper ou `whisper-cli` | Moteur ASR local sélectionné | Requis selon `asr.default_engine` ; faster-whisper s'installe avec `nemo deps tools install` (`NEMO_FASTER_WHISPER_WORKER_BIN` permet de désigner un autre binaire) |
| Modèle ASR (`tiny` à `large-v3`) | Poids locaux du moteur | Téléchargés depuis des révisions Hugging Face épinglées, puis vérifiés avant installation |
| [Poppler](https://poppler.freedesktop.org/) | Extraction PDF (`pdftotext`, `pdfimages`, `pdftoppm`) | Requis pour l'extraction PDF |
| [Tesseract](https://github.com/tesseract-ocr/tesseract) | OCR complémentaire des PDF image | Optionnel |
| [Typst](https://typst.app/) | Compilation des supports PDF | Optionnel |
| Ollama / llama.cpp | Fournisseurs LLM locaux | Optionnels ; configuration séparée |
| ALSA (Linux) | Bibliothèque native (`libasound.so.2`) nécessaire au chargement du binaire Linux, pour l'audio CPAL | Requise au runtime ; contrôlée avant installation, distincte des outils externes `nemo-deps`. Le trousseau passe par le service de secrets de la session D-Bus (GNOME Keyring, KWallet), sans bibliothèque système |
| Clé API LLM | Fournisseur distant | Optionnelle |

Après l'installation de Nemo, lance `nemo doctor` pour inspecter le vault et les
outils externes. Le catalogue intégré permet d'afficher les sources connues
(`nemo deps list`) et de préparer l'installation des composants automatisables.
Le worker faster-whisper est installé par `nemo deps tools install` (dernière
release, vérifiée avec `SHA256SUMS.txt` et son manifeste de capacités) ;
`NEMO_FASTER_WHISPER_WORKER_BIN` permet de désigner un autre binaire. Les
modèles ASR peuvent être téléchargés par Nemo depuis les révisions Hugging
Face épinglées dans son catalogue, avec vérification cryptographique avant leur
publication dans le cache. Consulte le [guide ASR](./asr.md) avant de préparer
une installation de transcription.
L'installation affiche son plan et demande une confirmation ; en mode non
interactif, utilise explicitement `--yes`. Consulte le [guide des dépendances](./dependencies.md)
pour les limites par plateforme et les prérequis de compilation.

### Bibliothèques natives requises sous Linux

Les archives Linux de Nemo sont des binaires liés dynamiquement. Une bibliothèque
runtime doit donc être disponible pour que le chargeur Linux puisse démarrer
Nemo :

- `libasound.so.2` : backend ALSA de CPAL, utilisé par les fonctions de capture audio.

Cette bibliothèque est fréquemment déjà installée sur une édition de bureau
Ubuntu/Fedora/Arch, car elle fait partie de la pile audio courante. Elle n'est
toutefois pas garantie sur une installation serveur/minimale ou dans un
conteneur. L'installateur Linux vérifie les dépendances ELF du binaire avant de
le copier dans `~/.local/bin` et indique les bibliothèques absentes.

Le trousseau système ne demande aucune bibliothèque : Nemo parle directement au
service de secrets par D-Bus. L'accès effectif aux clés nécessite une session
D-Bus et un service de secrets actif (GNOME Keyring, KWallet) ; sans lui, garde
la clé dans une variable d'environnement (`--api-key-env`).

Installe le paquet runtime correspondant à ta distribution :

**Ubuntu 24.04 LTS :**

```bash
sudo apt update
sudo apt install -y libasound2t64
```

Sur Ubuntu 22.04 et les versions antérieures qui ne proposent pas le paquet
`t64`, utilise `libasound2` à la place de `libasound2t64` :

```bash
sudo apt install -y libasound2
```

**Fedora :**

```bash
sudo dnf install -y alsa-lib
```

**Arch Linux :**

```bash
sudo pacman -Syu --needed alsa-lib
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
