#!/usr/bin/env bash
set -Eeuo pipefail

REPOSITORY="Dasero197/nemo"
INSTALL_DIR="${HOME:?HOME doit être défini}/.local/bin"
VERSION="latest"
NO_PATH=false

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

check_linux_runtime_libraries() {
  local binary="$1"
  local output missing status=0

  command -v ldd >/dev/null 2>&1 || {
    printf 'ERREUR: ldd est nécessaire pour vérifier les bibliothèques runtime de Nemo sous Linux.\n' >&2
    return 1
  }

  output="$(ldd "$binary" 2>&1)" || status=$?
  missing="$(printf '%s\n' "$output" | awk '$2 == "=>" && $3 == "not" && $4 == "found" { print $1 }')"

  # Une glibc trop ancienne n'apparaît pas comme bibliothèque manquante mais comme
  # « version `GLIBC_x.y' not found » : on la nomme au lieu d'un échec générique.
  local glibc_required
  glibc_required="$(printf '%s\n' "$output" | grep -o "GLIBC_[0-9.]*' not found" | sed "s/' not found//" | sort -Vu | tail -n 1 || true)"
  if [[ -n "$glibc_required" ]]; then
    printf 'ERREUR: glibc trop ancienne pour ce binaire Nemo : %s est requise.\n' "${glibc_required#GLIBC_}" >&2
    printf 'Mets à jour la distribution, ou compile Nemo depuis les sources (docs/installation.md, « Option C — Compilation depuis les sources »).\n' >&2
    return 1
  fi

  if [[ -n "$missing" ]]; then
    printf 'ERREUR: bibliothèques natives manquantes pour démarrer Nemo :\n' >&2
    printf '%s\n' "$missing" | while IFS= read -r library; do
      [[ -n "$library" ]] && printf '  - %s\n' "$library" >&2
    done
    printf 'Installe les paquets runtime correspondants, puis relance l’installation.\n' >&2
    printf 'Commandes Ubuntu, Fedora et Arch : https://github.com/Dasero197/nemo/blob/main/docs/installation.md#bibliothèques-natives-requises-sous-linux\n' >&2
    return 1
  fi

  if ((status != 0)); then
    printf 'ERREUR: impossible de vérifier les bibliothèques du binaire Nemo avec ldd :\n%s\n' "$output" >&2
    return 1
  fi
}

usage() {
  cat <<'EOF'
Usage: scripts/install.sh [--version VERSION] [--no-path]

Télécharge et installe le dernier binaire Nemo publié sur GitHub Releases.
L'installation remplace une version Nemo existante dans ~/.local/bin.

Options:
  --version VERSION  Installer un tag précis (par défaut : dernière release)
  --no-path          Ne pas modifier les fichiers de démarrage du shell
  -h, --help         Afficher cette aide
EOF
}

while (($#)); do
  case "$1" in
    --version)
      (($# >= 2)) || fail "--version attend un tag"
      VERSION="$2"
      shift
      ;;
    --no-path)
      NO_PATH=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "option inconnue : $1"
      ;;
  esac
  shift
done

[[ "$VERSION" == "latest" || "$VERSION" =~ ^v?[[:alnum:]][[:alnum:]._-]*$ ]] \
  || fail "tag de version invalide : $VERSION"

for command_name in curl tar install mktemp mv mkdir rm uname awk grep dirname cat cp; do
  command -v "$command_name" >/dev/null 2>&1 || fail "commande requise absente : $command_name"
done

OS="$(uname -s)"
ARCH="$(uname -m)"
case "$OS/$ARCH" in
  Linux/x86_64) ASSET="nemo-linux-x86_64.tar.gz" ;;
  Darwin/arm64|Darwin/aarch64) ASSET="nemo-macos-aarch64.tar.gz" ;;
  Darwin/x86_64) ASSET="nemo-macos-x86_64.tar.gz" ;;
  *)
    fail "plateforme non prise en charge : $OS/$ARCH (Windows : utiliser install.ps1)"
    ;;
esac

INSTALLED_BINARY="$INSTALL_DIR/nemo"
if [[ -L "$INSTALLED_BINARY" ]]; then
  fail "refus de remplacer le lien symbolique : $INSTALLED_BINARY"
fi
if [[ -e "$INSTALLED_BINARY" && ! -f "$INSTALLED_BINARY" ]]; then
  fail "la destination existe mais n'est pas un fichier régulier : $INSTALLED_BINARY"
fi

if [[ "$VERSION" == "latest" ]]; then
  RELEASE_JSON="$(curl --fail --silent --show-error --location \
    "https://api.github.com/repos/$REPOSITORY/releases/latest")" \
    || fail "impossible de vérifier la dernière release Nemo"
  VERSION="$(printf '%s\n' "$RELEASE_JSON" | awk -F '"' '/"tag_name"[[:space:]]*:/ { print $4; exit }')"
  [[ -n "$VERSION" ]] || fail "la réponse GitHub ne contient pas de tag de release"
fi

[[ "$VERSION" =~ ^v?[[:alnum:]][[:alnum:]._-]*$ ]] || fail "tag de release invalide : $VERSION"
TARGET_VERSION="${VERSION#v}"
if [[ -f "$INSTALLED_BINARY" && -x "$INSTALLED_BINARY" ]]; then
  INSTALLED_OUTPUT="$("$INSTALLED_BINARY" --version 2>/dev/null || true)"
  INSTALLED_VERSION="$(printf '%s\n' "$INSTALLED_OUTPUT" | awk 'NF { version = $NF } END { print version }')"
  INSTALLED_VERSION="${INSTALLED_VERSION#v}"
  if [[ -n "$INSTALLED_VERSION" && "$INSTALLED_VERSION" == "$TARGET_VERSION" ]]; then
    printf 'Nemo %s est déjà installé ; aucun téléchargement nécessaire.\n' "$TARGET_VERSION"
    exit 0
  fi
fi

RELEASE_URL="https://github.com/$REPOSITORY/releases/download/$VERSION"

TEMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf -- "$TEMP_DIR"
}
trap cleanup EXIT

ARCHIVE="$TEMP_DIR/$ASSET"
CHECKSUMS="$TEMP_DIR/SHA256SUMS.txt"
printf 'Téléchargement de Nemo (%s)...\n' "$ASSET" >&2
curl --fail --show-error --location --progress-bar "$RELEASE_URL/$ASSET" --output "$ARCHIVE" \
  || fail "impossible de télécharger $ASSET pour $VERSION ; vérifie qu'une release existe"
printf 'Téléchargement des sommes de contrôle...\n' >&2
curl --fail --show-error --location --progress-bar "$RELEASE_URL/SHA256SUMS.txt" --output "$CHECKSUMS" \
  || fail "impossible de télécharger les sommes de contrôle de la release"

EXPECTED_HASH="$(awk -v asset="$ASSET" '$2 == asset { print $1; found = 1 } END { if (!found) exit 1 }' "$CHECKSUMS")" \
  || fail "aucune somme SHA-256 publiée pour $ASSET"
if command -v sha256sum >/dev/null 2>&1; then
  ACTUAL_HASH="$(sha256sum "$ARCHIVE" | awk '{ print $1 }')"
elif command -v shasum >/dev/null 2>&1; then
  ACTUAL_HASH="$(shasum -a 256 "$ARCHIVE" | awk '{ print $1 }')"
else
  fail "sha256sum ou shasum est nécessaire pour vérifier le téléchargement"
fi
[[ "$ACTUAL_HASH" == "$EXPECTED_HASH" ]] || fail "la somme SHA-256 de $ASSET ne correspond pas"

tar -xzf "$ARCHIVE" -C "$TEMP_DIR"
BUILT_BINARY="$TEMP_DIR/nemo/nemo"
DEFAULTS_FILE="$TEMP_DIR/nemo/config/defaults.json"
[[ -f "$BUILT_BINARY" && -f "$DEFAULTS_FILE" ]] \
  || fail "archive invalide : binaire ou config/defaults.json absent"

if [[ "$OS" == Linux ]]; then
  check_linux_runtime_libraries "$BUILT_BINARY" \
    || fail "installation annulée : Nemo ne pourrait pas démarrer sur ce système"
fi

mkdir -p -- "$INSTALL_DIR"

INSTALL_TMP="$(mktemp "$INSTALL_DIR/.nemo.XXXXXX")"
install -m 0755 "$BUILT_BINARY" "$INSTALL_TMP"
mv -f -- "$INSTALL_TMP" "$INSTALLED_BINARY"

case "$OS" in
  Linux)
    DATA_DIR="${XDG_DATA_HOME:-${HOME:?HOME doit être défini}/.local/share}/nemo"
    ;;
  Darwin)
    DATA_DIR="$HOME/Library/Application Support/org.Nemo.Nemo"
    ;;
esac
mkdir -p -- "$DATA_DIR"
DEFAULTS_TMP="$(mktemp "$DATA_DIR/.defaults.XXXXXX")"
install -m 0644 "$DEFAULTS_FILE" "$DEFAULTS_TMP"
mv -f -- "$DEFAULTS_TMP" "$DATA_DIR/defaults.json"

# Licences des polices intégrées au binaire (Inter, DejaVu) : copiées à côté de
# defaults.json pour que l'installation reste conforme sans garder l'archive.
LICENSES_SOURCE="$TEMP_DIR/nemo/licenses/fonts"
if [[ -d "$LICENSES_SOURCE" ]]; then
  LICENSES_DIR="$DATA_DIR/font-licenses"
  if [[ -L "$LICENSES_DIR" || ( -e "$LICENSES_DIR" && ! -d "$LICENSES_DIR" ) ]]; then
    printf 'ATTENTION: dossier des licences de polices ignoré (lien ou fichier) : %s\n' "$LICENSES_DIR" >&2
  else
    mkdir -p -- "$LICENSES_DIR"
    for license in "$LICENSES_SOURCE"/*; do
      [[ -f "$license" && ! -L "$license" ]] || continue
      LICENSE_TMP="$(mktemp "$LICENSES_DIR/.license.XXXXXX")"
      install -m 0644 "$license" "$LICENSE_TMP"
      mv -f -- "$LICENSE_TMP" "$LICENSES_DIR/$(basename -- "$license")"
    done
  fi
fi

# Les versions antérieures copiaient des scripts d'installation de dépendances.
# Nemo installe désormais ses dépendances lui-même (`nemo deps tools install`).
if [[ -d "$DATA_DIR/dependency-scripts" && ! -L "$DATA_DIR/dependency-scripts" ]]; then
  rm -rf -- "$DATA_DIR/dependency-scripts"
fi

append_path_block() {
  local target="$1"
  local marker="# Added by Nemo installer:"
  local parent temporary

  if [[ -L "$target" || ( -e "$target" && ! -f "$target" ) ]]; then
    printf 'ATTENTION: fichier de démarrage ignoré : %s\n' "$target" >&2
    return 1
  fi
  if [[ -f "$target" ]] && grep -Fq "$marker" "$target"; then
    return 0
  fi

  parent="$(dirname -- "$target")"
  mkdir -p -- "$parent" || {
    printf 'ATTENTION: impossible de créer le dossier : %s\n' "$parent" >&2
    return 1
  }
  temporary="$(mktemp "$parent/.nemo-path.XXXXXX")" || {
    printf 'ATTENTION: impossible de créer un fichier temporaire dans : %s\n' "$parent" >&2
    return 1
  }
  if [[ -f "$target" ]]; then
    cp -p "$target" "$temporary" || {
      printf 'ATTENTION: impossible de préserver le fichier : %s\n' "$target" >&2
      rm -f -- "$temporary"
      return 1
    }
  fi
  if [[ ! -f "$target" ]]; then
    chmod 0644 "$temporary" || {
      printf 'ATTENTION: impossible de définir les permissions du fichier : %s\n' "$temporary" >&2
      rm -f -- "$temporary"
      return 1
    }
  fi
  if ! printf '\n' >> "$temporary"; then
    printf 'ATTENTION: impossible de préparer le fichier : %s\n' "$target" >&2
    rm -f -- "$temporary"
    return 1
  fi
  if ! cat >> "$temporary" <<'EOF'
# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
EOF
  then
    printf 'ATTENTION: impossible de mettre à jour le fichier : %s\n' "$target" >&2
    rm -f -- "$temporary"
    return 1
  fi
  mv -f -- "$temporary" "$target" || {
    printf 'ATTENTION: impossible de remplacer le fichier : %s\n' "$target" >&2
    rm -f -- "$temporary"
    return 1
  }
}

if [[ "$NO_PATH" != true ]]; then
  case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*) ;;
    *)
      SHELL_NAME="${SHELL:-}"
      SHELL_NAME="${SHELL_NAME##*/}"
      case "$SHELL_NAME" in
        bash)
          append_path_block "$HOME/.profile" || printf 'ATTENTION: impossible de modifier ~/.profile.\n' >&2
          append_path_block "$HOME/.bashrc" || printf 'ATTENTION: impossible de modifier ~/.bashrc.\n' >&2
          ;;
        zsh)
          append_path_block "$HOME/.zprofile" || printf 'ATTENTION: impossible de modifier ~/.zprofile.\n' >&2
          append_path_block "$HOME/.zshrc" || printf 'ATTENTION: impossible de modifier ~/.zshrc.\n' >&2
          ;;
        fish)
          FISH_CONFIG="$HOME/.config/fish/conf.d/nemo-path.fish"
          if [[ -L "$FISH_CONFIG" || ( -e "$FISH_CONFIG" && ! -f "$FISH_CONFIG" ) ]]; then
            fail "fichier de configuration Fish non régulier : $FISH_CONFIG"
          fi
          mkdir -p "$(dirname -- "$FISH_CONFIG")"
          if [[ ! -e "$FISH_CONFIG" ]]; then
            printf 'fish_add_path "$HOME/.local/bin"\n' > "$FISH_CONFIG"
          fi
          ;;
        *)
          append_path_block "$HOME/.profile" || printf 'ATTENTION: impossible de modifier ~/.profile.\n' >&2
          printf 'ATTENTION: shell non reconnu (%s) ; vérifie que ~/.local/bin est dans PATH.\n' "$SHELL_NAME" >&2
          ;;
      esac
      ;;
  esac
fi

printf 'Nemo installé dans %s\n' "$INSTALLED_BINARY"
"$INSTALLED_BINARY" --version
printf 'Pour mettre à jour : relance ce script. Pour ce terminal : export PATH="%s:$PATH"\n' "$INSTALL_DIR"
