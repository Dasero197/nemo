#!/usr/bin/env bash
set -euo pipefail

MODEL="${1:-}"
case "$MODEL" in
    base|base-q5_1|small|small-q5_1) ;;
    *)
        printf 'Usage : %s <base|base-q5_1|small|small-q5_1>\n' "$0" >&2
        printf 'Le téléchargement est explicite ; aucun poids n\x27est récupéré automatiquement.\n' >&2
        exit 2
        ;;
esac

VERSION="${NEMO_WHISPER_CPP_VERSION:-v1.9.5}"
CACHE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}/nemo"
SOURCE_DIR="${NEMO_WHISPER_CPP_SOURCE:-$CACHE_ROOT/src/whisper.cpp-$VERSION}"
MODEL_DIR="${NEMO_WHISPER_MODEL_DIR:-$CACHE_ROOT/models/whisper}"
DOWNLOADER="$SOURCE_DIR/models/download-ggml-model.sh"

if [[ ! -d "$SOURCE_DIR/.git" || ! -f "$DOWNLOADER" ]]; then
    printf 'Sources whisper.cpp absentes : %s\n' "$SOURCE_DIR" >&2
    printf 'Exécute d\x27abord scripts/install-whisper.cpp.sh.\n' >&2
    exit 1
fi

CHECKED_OUT_VERSION="$(git -C "$SOURCE_DIR" describe --tags --exact-match HEAD 2>/dev/null || true)"
if [[ "$CHECKED_OUT_VERSION" != "$VERSION" ]]; then
    printf 'Les sources locales ne correspondent pas au tag %s (tag actuel : %s).\n' \
        "$VERSION" "${CHECKED_OUT_VERSION:-aucun}" >&2
    printf 'Exécute scripts/install-whisper.cpp.sh avec la même version.\n' >&2
    exit 1
fi

if ! command -v curl >/dev/null 2>&1 \
    && ! command -v wget >/dev/null 2>&1 \
    && ! command -v wget2 >/dev/null 2>&1; then
    printf 'Téléchargement impossible : installe curl, wget ou wget2.\n' >&2
    exit 1
fi

mkdir -p "$MODEL_DIR"
sh "$DOWNLOADER" "$MODEL" "$MODEL_DIR"
MODEL_PATH="$MODEL_DIR/ggml-$MODEL.bin"
if [[ ! -f "$MODEL_PATH" || -L "$MODEL_PATH" || ! -s "$MODEL_PATH" ]]; then
    printf 'Le modèle attendu est absent, vide ou est un lien symbolique : %s\n' "$MODEL_PATH" >&2
    exit 1
fi

printf '\nModèle disponible : %s\n' "$MODEL_PATH"
if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$MODEL_PATH"
fi
printf '\nUtilisation :\n  nemo transcribe <resource-ref> --model "%s" --language auto --threads 4\n' "$MODEL_PATH"
printf 'Ou définis NEMO_WHISPER_MODEL="%s".\n' "$MODEL_PATH"
