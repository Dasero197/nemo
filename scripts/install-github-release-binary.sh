#!/bin/sh
set -eu

if [ "$#" -ne 5 ]; then
    printf 'Usage: %s <repository> <tag> <asset> <archive-binary-path> <binary-name>\n' "$0" >&2
    exit 2
fi

REPOSITORY=$1
TAG=$2
ASSET_NAME=$3
ARCHIVE_BINARY_PATH=$4
BINARY_NAME=$5

case "$REPOSITORY" in
    */*) ;;
    *) printf 'Dépôt GitHub invalide.\n' >&2; exit 2 ;;
esac
case "$REPOSITORY" in
    ''|/*|*/|*//*|*[!A-Za-z0-9_./-]*)
        printf 'Dépôt GitHub invalide.\n' >&2
        exit 2
        ;;
esac
case "/$REPOSITORY/" in
    */../*|*/./*)
        printf 'Dépôt GitHub invalide.\n' >&2
        exit 2
        ;;
esac
case "$TAG" in
    ''|*[!A-Za-z0-9._-]*) printf 'Tag GitHub invalide.\n' >&2; exit 2 ;;
esac
case "$ASSET_NAME" in
    ''|*[!A-Za-z0-9._-]*) printf 'Nom d\''asset invalide.\n' >&2; exit 2 ;;
esac
case "$ARCHIVE_BINARY_PATH" in
    ''|/*|*/|*//*|*[!A-Za-z0-9_./-]*)
        printf "Chemin du binaire dans l'archive invalide.\n" >&2
        exit 2
        ;;
esac
case "/$ARCHIVE_BINARY_PATH/" in
    */../*|*/./*)
        printf "Chemin du binaire dans l'archive invalide.\n" >&2
        exit 2
        ;;
esac
case "$BINARY_NAME" in
    ''|*[!A-Za-z0-9._-]*) printf 'Nom de binaire invalide.\n' >&2; exit 2 ;;
esac

HOME_DIR=${HOME:?HOME doit être défini}
BIN_DIR="$HOME_DIR/.local/bin"
DESTINATION="$BIN_DIR/$BINARY_NAME"
mkdir -p "$BIN_DIR"
if [ -e "$DESTINATION" ] || [ -L "$DESTINATION" ]; then
    printf 'Le binaire existe déjà et ne sera pas écrasé : %s\n' "$DESTINATION" >&2
    exit 1
fi

for required_command in tar xz mktemp rm mkdir chmod ln grep cat; do
    if ! command -v "$required_command" >/dev/null 2>&1; then
        printf 'Commande requise absente : %s\n' "$required_command" >&2
        exit 1
    fi
done

TEMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/nemo-release-binary.XXXXXX")
INSTALL_TEMP=''
cleanup() {
    [ -z "$INSTALL_TEMP" ] || rm -f "$INSTALL_TEMP"
    rm -rf "$TEMP_DIR"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

ARCHIVE="$TEMP_DIR/$ASSET_NAME"
EXTRACTED_BINARY="$TEMP_DIR/$BINARY_NAME"
URL="https://github.com/$REPOSITORY/releases/download/$TAG/$ASSET_NAME"
printf 'Téléchargement de %s depuis %s. La progression est affichée ci-dessous.\n' "$ASSET_NAME" "$REPOSITORY" >&2
if command -v curl >/dev/null 2>&1; then
    curl --fail --show-error --location --progress-bar "$URL" --output "$ARCHIVE"
elif command -v wget >/dev/null 2>&1; then
    wget --https-only --progress=bar:force:noscroll --output-document="$ARCHIVE" "$URL"
elif command -v wget2 >/dev/null 2>&1; then
    wget2 --https-only --progress=bar:force:noscroll --output-document="$ARCHIVE" "$URL"
else
    printf 'Téléchargement impossible : installe curl, wget ou wget2.\n' >&2
    exit 1
fi

if [ ! -s "$ARCHIVE" ] || [ -L "$ARCHIVE" ]; then
    printf 'Archive téléchargée absente, vide ou symbolique.\n' >&2
    exit 1
fi
# N'extraire que le chemin déclaré dans le catalogue ; aucun fichier arbitraire
# de l'archive n'est écrit sur le système.
tar -tJf "$ARCHIVE" > "$TEMP_DIR/archive-list.txt"
if ! grep -Fqx "$ARCHIVE_BINARY_PATH" "$TEMP_DIR/archive-list.txt"; then
    printf 'Binaire attendu absent de l\''archive : %s\n' "$ARCHIVE_BINARY_PATH" >&2
    exit 1
fi
tar -xJOf "$ARCHIVE" "$ARCHIVE_BINARY_PATH" > "$EXTRACTED_BINARY"
if [ ! -s "$EXTRACTED_BINARY" ] || [ -L "$EXTRACTED_BINARY" ]; then
    printf 'Binaire extrait absent, vide ou symbolique.\n' >&2
    exit 1
fi
chmod 0755 "$EXTRACTED_BINARY"
"$EXTRACTED_BINARY" --version >/dev/null

# Le fichier temporaire est créé sur le même système de fichiers que la cible.
# ln publie atomiquement et échoue si une autre installation a gagné la course.
INSTALL_TEMP=$(mktemp "$BIN_DIR/.$BINARY_NAME.XXXXXX")
cat "$EXTRACTED_BINARY" > "$INSTALL_TEMP"
chmod 0755 "$INSTALL_TEMP"
if ! ln "$INSTALL_TEMP" "$DESTINATION"; then
    printf 'La destination a été créée entre-temps ; aucun fichier n\''a été écrasé : %s\n' "$DESTINATION" >&2
    exit 1
fi
rm -f "$INSTALL_TEMP"
INSTALL_TEMP=''

printf '%s installé : %s\n' "$BINARY_NAME" "$DESTINATION"
printf 'Version : '
"$DESTINATION" --version
