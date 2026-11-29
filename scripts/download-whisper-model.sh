#!/bin/sh
set -eu

MODEL="${1:-}"
case "$MODEL" in
    base|base-q5_1|small|small-q5_1) ;;
    *)
        printf 'Usage : %s <base|base-q5_1|small|small-q5_1>\n' "$0" >&2
        printf 'Le téléchargement est explicite ; aucun poids n\x27est récupéré automatiquement.\n' >&2
        exit 2
        ;;
esac

CACHE_HOME="${XDG_CACHE_HOME:-${HOME:?HOME doit être défini}/.cache}"
CACHE_ROOT="$CACHE_HOME/nemo"
MODEL_DIR="${NEMO_WHISPER_MODEL_DIR:-$CACHE_ROOT/models/whisper}"
MODEL_FILENAME="${NEMO_WHISPER_MODEL_FILENAME:-ggml-$MODEL.bin}"
MODEL_REPOSITORY="${NEMO_WHISPER_MODEL_REPOSITORY:-ggerganov/whisper.cpp}"
MODEL_REVISION="${NEMO_WHISPER_MODEL_REVISION:-main}"
MODEL_SHA256="${NEMO_WHISPER_MODEL_SHA256:-}"
MODEL_PATH="${NEMO_WHISPER_MODEL_PATH:-$MODEL_DIR/$MODEL_FILENAME}"

if ! command -v curl >/dev/null 2>&1 \
    && ! command -v wget >/dev/null 2>&1 \
    && ! command -v wget2 >/dev/null 2>&1; then
    printf 'Téléchargement impossible : installe curl, wget ou wget2.\n' >&2
    exit 1
fi
case "$MODEL_FILENAME" in
    ''|.|..|*[!A-Za-z0-9._-]*)
        printf 'Nom de fichier du modèle invalide.\n' >&2
        exit 2
        ;;
esac
case "$MODEL_REVISION" in
    ''|*[!A-Za-z0-9._-]*)
        printf 'Révision du modèle invalide.\n' >&2
        exit 2
        ;;
esac
case "$MODEL_REPOSITORY" in
    */*)
        REPOSITORY_OWNER=${MODEL_REPOSITORY%%/*}
        REPOSITORY_NAME=${MODEL_REPOSITORY#*/}
        case "$REPOSITORY_OWNER" in
            ''|*[!A-Za-z0-9_.-]*) printf 'Dépôt du modèle invalide.\n' >&2; exit 2 ;;
        esac
        case "$REPOSITORY_NAME" in
            ''|*[!A-Za-z0-9_.-]*) printf 'Dépôt du modèle invalide.\n' >&2; exit 2 ;;
        esac
        case "$REPOSITORY_NAME" in
            */*) printf 'Dépôt du modèle invalide.\n' >&2; exit 2 ;;
        esac
        ;;
    *) printf 'Dépôt du modèle invalide.\n' >&2; exit 2 ;;
esac
if [ -n "$MODEL_SHA256" ]; then
    case "$MODEL_SHA256" in
        *[!A-Fa-f0-9]*) printf 'SHA-256 du modèle invalide.\n' >&2; exit 2 ;;
    esac
    if [ "${#MODEL_SHA256}" -ne 64 ]; then
        printf 'SHA-256 du modèle invalide.\n' >&2
        exit 2
    fi
fi

MODEL_NAME="$(basename "$MODEL_PATH")"
MODEL_DIR="$(dirname "$MODEL_PATH")"
if [ -z "$MODEL_NAME" ] || [ "$MODEL_NAME" = "." ] || [ "$MODEL_NAME" = ".." ]; then
    printf 'Le chemin cible du modèle doit désigner un fichier.\n' >&2
    exit 2
fi
mkdir -p "$MODEL_DIR"
if [ -d "$MODEL_PATH" ]; then
    printf 'Le chemin cible désigne un répertoire, pas un fichier : %s\n' "$MODEL_PATH" >&2
    exit 2
fi
if [ -e "$MODEL_PATH" ] || [ -L "$MODEL_PATH" ]; then
    printf 'Le modèle existe déjà et ne sera pas écrasé : %s\n' "$MODEL_PATH" >&2
    exit 1
fi
TEMP_MODEL="$(mktemp "$MODEL_DIR/.ggml-$MODEL.XXXXXX")"
cleanup() {
    rm -f "$TEMP_MODEL"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

MODEL_URL="https://huggingface.co/$MODEL_REPOSITORY/resolve/$MODEL_REVISION/$MODEL_FILENAME"
printf 'Téléchargement du modèle Whisper %s. Cette opération peut prendre plusieurs minutes.\n' "$MODEL_FILENAME" >&2
if command -v curl >/dev/null 2>&1; then
    # curl écrit sa barre de progression sur stderr ; stdout reste libre pour le renderer.
    curl --fail --show-error --location --progress-bar "$MODEL_URL" --output "$TEMP_MODEL"
elif command -v wget >/dev/null 2>&1; then
    wget --https-only --progress=bar:force:noscroll --output-document="$TEMP_MODEL" "$MODEL_URL"
else
    wget2 --https-only --progress=bar:force:noscroll --output-document="$TEMP_MODEL" "$MODEL_URL"
fi
if [ ! -f "$TEMP_MODEL" ] || [ -L "$TEMP_MODEL" ] || [ ! -s "$TEMP_MODEL" ]; then
    printf 'Le téléchargement du modèle est absent, vide ou symbolique.\n' >&2
    exit 1
fi
MODEL_BYTES="$(wc -c < "$TEMP_MODEL" | tr -d '[:space:]')"
case "$MODEL_BYTES" in
    ''|*[!0-9]*) printf 'Taille du modèle invalide.\n' >&2; exit 1 ;;
esac
if [ "$MODEL_BYTES" -lt 1048576 ]; then
    printf 'Le fichier reçu est trop petit pour être un modèle Whisper : %s octets.\n' "$MODEL_BYTES" >&2
    exit 1
fi
if [ -n "$MODEL_SHA256" ]; then
    if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL_SHA256="$(sha256sum "$TEMP_MODEL" | awk '{print tolower($1)}')"
    elif command -v shasum >/dev/null 2>&1; then
        ACTUAL_SHA256="$(shasum -a 256 "$TEMP_MODEL" | awk '{print tolower($1)}')"
    else
        printf 'Vérification SHA-256 impossible : installe sha256sum ou shasum.\n' >&2
        exit 1
    fi
    EXPECTED_SHA256="$(printf '%s' "$MODEL_SHA256" | tr '[:upper:]' '[:lower:]')"
    if [ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]; then
        printf 'SHA-256 incorrect pour le modèle reçu.\nAttendu : %s\nReçu : %s\n' "$EXPECTED_SHA256" "$ACTUAL_SHA256" >&2
        exit 1
    fi
fi

# Le temporaire et la cible partagent le même système de fichiers ; ln est atomique
# et échoue si une autre instance a créé la cible entre-temps.
if ! ln "$TEMP_MODEL" "$MODEL_PATH"; then
    printf 'Le modèle existe déjà ou ne peut pas être publié : %s\n' "$MODEL_PATH" >&2
    exit 1
fi

printf '\nModèle disponible : %s\n' "$MODEL_PATH"
if [ -n "$MODEL_SHA256" ]; then
    printf 'SHA-256 vérifié : %s\n' "$ACTUAL_SHA256"
elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$MODEL_PATH"
elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$MODEL_PATH"
fi
printf '\nUtilisation :\n  nemo transcribe <resource-ref> --model "%s" --language auto --threads 4\n' "$MODEL_PATH"
printf 'Ou définis NEMO_WHISPER_MODEL="%s".\n' "$MODEL_PATH"
