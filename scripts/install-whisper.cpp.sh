#!/usr/bin/env bash
set -euo pipefail

VERSION="${NEMO_WHISPER_CPP_VERSION:-v1.9.5}"
CACHE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/nemo"
SOURCE_DIR="${NEMO_WHISPER_CPP_SOURCE:-$CACHE_ROOT/src/whisper.cpp-$VERSION}"
INSTALL_BIN="${NEMO_WHISPER_CLI_BIN:-$HOME/.local/bin/whisper-cli}"
JOBS="${NEMO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || printf '4')}"
if [[ ! "$JOBS" =~ ^[1-9][0-9]*$ ]]; then
    printf 'NEMO_BUILD_JOBS doit être un entier strictement positif.\n' >&2
    exit 2
fi

for command_name in git cmake c++ make; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        printf 'Dépendance manquante : %s\n' "$command_name" >&2
        printf 'Fedora : sudo dnf install git cmake gcc-c++ make\n' >&2
        printf 'Debian/Ubuntu : sudo apt install git cmake g++ make\n' >&2
        exit 1
    fi
done

if [[ -d "$SOURCE_DIR/.git" ]]; then
    if [[ -n "$(git -C "$SOURCE_DIR" status --porcelain --untracked-files=no)" ]]; then
        printf 'Le dépôt whisper.cpp contient des modifications suivies : %s\n' "$SOURCE_DIR" >&2
        printf 'Conserve ou nettoie ces modifications avant de relancer le script.\n' >&2
        exit 1
    fi
    git -C "$SOURCE_DIR" fetch --tags --force
    git -C "$SOURCE_DIR" checkout --detach "$VERSION"
elif [[ -e "$SOURCE_DIR" ]]; then
    printf 'Le chemin source existe mais ne contient pas un dépôt Git : %s\n' "$SOURCE_DIR" >&2
    exit 1
else
    mkdir -p "$(dirname "$SOURCE_DIR")"
    git clone --depth 1 --branch "$VERSION" https://github.com/ggml-org/whisper.cpp.git "$SOURCE_DIR"
fi

if [[ "$(git -C "$SOURCE_DIR" describe --tags --exact-match HEAD 2>/dev/null || true)" != "$VERSION" ]]; then
    printf 'Le checkout ne correspond pas au tag attendu %s.\n' "$VERSION" >&2
    exit 1
fi

cmake -S "$SOURCE_DIR" -B "$SOURCE_DIR/build" \
    -DCMAKE_BUILD_TYPE=Release \
    -DGGML_NATIVE=ON
cmake --build "$SOURCE_DIR/build" --target whisper-cli --config Release --parallel "$JOBS"

BUILT_BINARY="$SOURCE_DIR/build/bin/whisper-cli"
if [[ ! -x "$BUILT_BINARY" ]]; then
    printf 'La compilation n\x27a pas produit %s\n' "$BUILT_BINARY" >&2
    exit 1
fi

mkdir -p "$(dirname "$INSTALL_BIN")"
install -m 0755 "$BUILT_BINARY" "$INSTALL_BIN"
printf '\nwhisper-cli installé : %s\n' "$INSTALL_BIN"
"$INSTALL_BIN" --version
printf '\nSources : %s\n' "$SOURCE_DIR"
printf 'Aucun modèle n\x27a été téléchargé. Utilise scripts/download-whisper-model.sh explicitement.\n'
