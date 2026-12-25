#!/usr/bin/env bash
set -Eeuo pipefail

HOME_DIR="${HOME:?HOME doit être défini}"
VERSION="${NEMO_WHISPER_CPP_VERSION:-v1.9.6}"
CACHE_ROOT="${XDG_CACHE_HOME:-$HOME_DIR/.cache}/nemo"
SOURCE_DIR="${NEMO_WHISPER_CPP_SOURCE:-$CACHE_ROOT/src/whisper.cpp-$VERSION}"
INSTALL_BIN="${NEMO_WHISPER_CLI_BIN:-$HOME_DIR/.local/bin/whisper-cli}"
MODEL_DIR="${NEMO_WHISPER_MODEL_DIR:-$CACHE_ROOT/models/whisper}"
SEARCH_HOME=false
EXTRA_SEARCH_DIRS=()

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 2
}

warn() {
  printf 'ATTENTION: %s\n' "$*" >&2
}

usage() {
  cat <<'EOF'
Usage: scripts/find-whisper.sh [--search-home] [--search-dir DIR ...]

Repère whisper-cli et les modèles GGML non vides sans les exécuter ni les déplacer.
Les chemins d'installation/téléchargement Nemo et les emplacements usuels sont
recherchés par défaut.

Options:
  --search-home     Recherche récursivement tout HOME (peut être longue).
  --search-dir DIR  Ajoute un dossier de recherche récursive (répétable).
  -h, --help        Affiche cette aide.
EOF
}

while (($#)); do
  case "$1" in
    --search-home)
      SEARCH_HOME=true
      ;;
    --search-dir)
      (($# >= 2)) || fail "--search-dir attend un chemin"
      [[ -d "$2" && -r "$2" ]] || fail "dossier de recherche absent ou illisible : $2"
      EXTRA_SEARCH_DIRS+=("$2")
      shift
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

for command_name in find mktemp rm cat; do
  command -v "$command_name" >/dev/null 2>&1 || fail "commande requise absente : $command_name"
done

candidate_file="$(mktemp "${TMPDIR:-/tmp}/nemo-whisper-find.XXXXXX")"
trap 'rm -f -- "$candidate_file"' EXIT

SEARCH_DIRS=()
if [[ "$SEARCH_HOME" == true ]]; then
  warn "recherche récursive dans $HOME_DIR ; elle peut prendre du temps"
  SEARCH_DIRS+=("$HOME_DIR")
else
  SEARCH_DIRS+=(
    "$MODEL_DIR"
    "$SOURCE_DIR/models"
    "$HOME_DIR/whisper.cpp/models"
    "$HOME_DIR/.cache/whisper"
    "$HOME_DIR/.local/share/whisper"
    "$HOME_DIR/Models"
    "$HOME_DIR/models"
    "$HOME_DIR/Downloads"
    /usr/share/whisper
    /usr/local/share/whisper
  )
fi
if ((${#EXTRA_SEARCH_DIRS[@]} > 0)); then
  SEARCH_DIRS+=("${EXTRA_SEARCH_DIRS[@]}")
fi

PATH_BINARY=""
if command -v whisper-cli >/dev/null 2>&1; then
  PATH_BINARY="$(command -v whisper-cli)"
fi

BINARY_CANDIDATES=(
  "$INSTALL_BIN"
  "$SOURCE_DIR/build/bin/whisper-cli"
  /usr/local/bin/whisper-cli
  /usr/bin/whisper-cli
)
if [[ -n "$PATH_BINARY" ]]; then
  BINARY_CANDIDATES+=("$PATH_BINARY")
fi
MODEL_CANDIDATES=()
if [[ -n "${NEMO_WHISPER_MODEL:-}" ]]; then
  MODEL_CANDIDATES+=("$NEMO_WHISPER_MODEL")
fi

SEARCHED_DIRS=()
for search_dir in "${SEARCH_DIRS[@]}"; do
  [[ -d "$search_dir" ]] || continue
  if [[ "$search_dir" != /* ]]; then
    search_dir="$PWD/$search_dir"
  fi
  already_searched=false
  for previous_dir in ${SEARCHED_DIRS[@]+"${SEARCHED_DIRS[@]}"}; do
    if [[ "$previous_dir" == "$search_dir" ]]; then
      already_searched=true
      break
    fi
  done
  [[ "$already_searched" == false ]] || continue
  SEARCHED_DIRS+=("$search_dir")
  if [[ ! -r "$search_dir" ]]; then
    warn "dossier illisible, ignoré : $search_dir"
    continue
  fi
  if ! find "$search_dir" -type f \( -name whisper-cli -o -name 'ggml-*.bin' \) -print0 >> "$candidate_file"; then
    warn "recherche incomplète dans : $search_dir"
  fi
done

while IFS= read -r -d '' candidate; do
  case "${candidate##*/}" in
    whisper-cli)
      BINARY_CANDIDATES+=("$candidate")
      ;;
    ggml-*.bin)
      MODEL_CANDIDATES+=("$candidate")
      ;;
  esac
done < "$candidate_file"

absolute_path() {
  if [[ "$1" == /* ]]; then
    printf '%s\n' "$1"
  else
    printf '%s/%s\n' "$PWD" "$1"
  fi
}

FOUND_BINARIES=()
for candidate in ${BINARY_CANDIDATES[@]+"${BINARY_CANDIDATES[@]}"}; do
  [[ -f "$candidate" && -x "$candidate" ]] || continue
  candidate="$(absolute_path "$candidate")"
  already_found=false
  for previous in ${FOUND_BINARIES[@]+"${FOUND_BINARIES[@]}"}; do
    if [[ "$previous" == "$candidate" ]]; then
      already_found=true
      break
    fi
  done
  [[ "$already_found" == true ]] || FOUND_BINARIES+=("$candidate")
done

FOUND_MODELS=()
for candidate in ${MODEL_CANDIDATES[@]+"${MODEL_CANDIDATES[@]}"}; do
  [[ -f "$candidate" && ! -L "$candidate" && -s "$candidate" ]] || continue
  candidate="$(absolute_path "$candidate")"
  already_found=false
  for previous in ${FOUND_MODELS[@]+"${FOUND_MODELS[@]}"}; do
    if [[ "$previous" == "$candidate" ]]; then
      already_found=true
      break
    fi
  done
  [[ "$already_found" == true ]] || FOUND_MODELS+=("$candidate")
done

printf 'Exécutable whisper-cli :\n'
if ((${#FOUND_BINARIES[@]} == 0)); then
  printf '  Aucun binaire exécutable trouvé.\n'
else
  for binary in "${FOUND_BINARIES[@]}"; do
    if [[ "$binary" == "$PATH_BINARY" ]]; then
      printf '  %q (déjà dans PATH)\n' "$binary"
    else
      printf '  %q\n' "$binary"
      printf '  Pour le déclarer à Nemo : nemo config asr local set-whisper-cpp-program %q\n' "$binary"
    fi
  done
fi

printf '\nModèles GGML non vides :\n'
if ((${#FOUND_MODELS[@]} == 0)); then
  printf '  Aucun modèle trouvé.\n'
else
  for model in "${FOUND_MODELS[@]}"; do
    printf '  %q\n' "$model"
  done
  printf '  Nemo ne prend pas de chemin de modèle : ses modèles se gèrent avec nemo deps asr-models.\n'
fi

if ((${#FOUND_BINARIES[@]} == 0)); then
  printf '\nÉtat incomplet : aucun exécutable whisper-cli trouvé. Installe-le avec `nemo deps tools install whisper_cli`, ou déclare le tien avec `nemo config asr local set-whisper-cpp-program <chemin>`.\n' >&2
  if [[ "$SEARCH_HOME" == false ]]; then
    printf 'Pour élargir la recherche : scripts/find-whisper.sh --search-home\n' >&2
  fi
  exit 1
fi
