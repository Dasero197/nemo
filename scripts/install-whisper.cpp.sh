#!/bin/sh
set -eu

VERSION="${NEMO_WHISPER_CPP_VERSION:-v1.9.5}"
REPOSITORY="${NEMO_WHISPER_CPP_REPOSITORY:-ggml-org/whisper.cpp}"
BUILD_TARGET="${NEMO_WHISPER_BUILD_TARGET:-whisper-cli}"
CACHE_ROOT="${XDG_CACHE_HOME:-${HOME:?HOME doit être défini}/.cache}/nemo"
SOURCE_DIR="${NEMO_WHISPER_CPP_SOURCE:-$CACHE_ROOT/src/whisper.cpp-$VERSION}"
INSTALL_BIN="${NEMO_WHISPER_CLI_BIN:-$HOME/.local/bin/whisper-cli}"
JOBS="${NEMO_BUILD_JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || printf '4')}"

case "$JOBS" in
    ''|*[!0-9]*) printf 'Nombre de tâches invalide.\n' >&2; exit 2 ;;
esac
if [ "$JOBS" -le 0 ]; then
    printf 'Nombre de tâches invalide.\n' >&2
    exit 2
fi
case "$VERSION" in
    ''|*[!A-Za-z0-9._-]*) printf 'Version whisper.cpp invalide.\n' >&2; exit 2 ;;
esac
case "$REPOSITORY" in
    */*)
        REPOSITORY_OWNER=${REPOSITORY%%/*}
        REPOSITORY_NAME=${REPOSITORY#*/}
        case "$REPOSITORY_OWNER" in
            ''|*[!A-Za-z0-9_.-]*) printf 'Dépôt whisper.cpp invalide.\n' >&2; exit 2 ;;
        esac
        case "$REPOSITORY_NAME" in
            ''|*[!A-Za-z0-9_.-]*|*/*) printf 'Dépôt whisper.cpp invalide.\n' >&2; exit 2 ;;
        esac
        ;;
    *) printf 'Dépôt whisper.cpp invalide.\n' >&2; exit 2 ;;
esac
case "$BUILD_TARGET" in
    ''|*[!A-Za-z0-9_-]*) printf 'Cible whisper.cpp invalide.\n' >&2; exit 2 ;;
esac

for command_name in git cmake make; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        printf 'Dépendance manquante : %s\n' "$command_name" >&2
        printf 'Fedora : sudo dnf install git cmake gcc-c++ make\n' >&2
        printf 'Debian/Ubuntu : sudo apt install git cmake g++ make\n' >&2
        printf 'macOS : xcode-select --install puis brew install cmake\n' >&2
        exit 1
    fi
done

if [ -n "${CXX:-}" ]; then
    CXX_COMPILER="$CXX"
    if ! command -v "$CXX_COMPILER" >/dev/null 2>&1; then
        printf 'Le compilateur indiqué par CXX est introuvable : %s\n' "$CXX_COMPILER" >&2
        exit 1
    fi
else
    CXX_COMPILER=""
    for compiler in c++ g++ clang++; do
        if command -v "$compiler" >/dev/null 2>&1; then
            CXX_COMPILER="$compiler"
            break
        fi
    done
    if [ -z "$CXX_COMPILER" ]; then
        printf 'Aucun compilateur C++ trouvé (c++, g++ ou clang++).\n' >&2
        exit 1
    fi
fi
export CXX="$CXX_COMPILER"

EXPECTED_HTTPS="https://github.com/$REPOSITORY.git"
EXPECTED_HTTPS_NO_SUFFIX="https://github.com/$REPOSITORY"
EXPECTED_SSH="git@github.com:$REPOSITORY.git"
EXPECTED_SSH_NO_SUFFIX="git@github.com:$REPOSITORY"
EXPECTED_SSH_URL="ssh://git@github.com/$REPOSITORY.git"
if [ -L "$SOURCE_DIR" ]; then
    printf 'Le répertoire source ne doit pas être un lien symbolique : %s\n' "$SOURCE_DIR" >&2
    exit 1
fi
if [ -e "$SOURCE_DIR/.git" ]; then
    if [ -n "$(git -C "$SOURCE_DIR" status --porcelain --untracked-files=no)" ]; then
        printf 'Le dépôt whisper.cpp contient des modifications suivies : %s\n' "$SOURCE_DIR" >&2
        printf 'Conserve ou nettoie ces modifications avant de relancer le script.\n' >&2
        exit 1
    fi
    REMOTE="$(git -C "$SOURCE_DIR" config --get remote.origin.url || true)"
    case "$REMOTE" in
        "$EXPECTED_HTTPS"|"$EXPECTED_HTTPS_NO_SUFFIX"|"$EXPECTED_SSH"|"$EXPECTED_SSH_NO_SUFFIX"|"$EXPECTED_SSH_URL") ;;
        *)
            printf 'Le dépôt source existant ne correspond pas à %s : %s\n' "$REPOSITORY" "${REMOTE:-aucun remote origin}" >&2
            exit 1
            ;;
    esac
    git -C "$SOURCE_DIR" fetch --tags --force
    git -C "$SOURCE_DIR" checkout --detach "$VERSION"
    git -C "$SOURCE_DIR" submodule update --init --recursive
elif [ -e "$SOURCE_DIR" ]; then
    printf 'Le chemin source existe mais ne contient pas un dépôt Git : %s\n' "$SOURCE_DIR" >&2
    exit 1
else
    mkdir -p "$(dirname "$SOURCE_DIR")"
    git clone --depth 1 --branch "$VERSION" --recurse-submodules "https://github.com/$REPOSITORY.git" "$SOURCE_DIR"
fi

if [ "$(git -C "$SOURCE_DIR" describe --tags --exact-match HEAD 2>/dev/null || true)" != "$VERSION" ]; then
    printf 'Le checkout ne correspond pas au tag attendu %s.\n' "$VERSION" >&2
    exit 1
fi

cmake -S "$SOURCE_DIR" -B "$SOURCE_DIR/build" \
    -DCMAKE_BUILD_TYPE=Release \
    -DGGML_NATIVE=ON
cmake --build "$SOURCE_DIR/build" --target "$BUILD_TARGET" --config Release --parallel "$JOBS"

BUILT_BINARY="$SOURCE_DIR/build/bin/$BUILD_TARGET"
if [ ! -x "$BUILT_BINARY" ]; then
    printf 'La compilation n\x27a pas produit %s\n' "$BUILT_BINARY" >&2
    exit 1
fi

mkdir -p "$(dirname "$INSTALL_BIN")"
INSTALL_TMP="$(mktemp "$(dirname "$INSTALL_BIN")/.whisper-cli.XXXXXX")"
cleanup() { rm -f "$INSTALL_TMP"; }
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
install -m 0755 "$BUILT_BINARY" "$INSTALL_TMP"
# Atomic replacement in the destination directory.
mv -f "$INSTALL_TMP" "$INSTALL_BIN"
trap - EXIT HUP INT TERM
printf '\nwhisper-cli installé : %s\n' "$INSTALL_BIN"
"$INSTALL_BIN" --version
printf '\nSources : %s\n' "$SOURCE_DIR"
printf 'Compilation terminée ; le modèle Whisper est téléchargé séparément par Nemo lorsque le plan d’installation le demande.\n'
