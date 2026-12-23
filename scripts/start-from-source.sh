#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
WORKER_SOURCE=""
WORKER_BIN=""
SETUP_WORKER=false
NEMO_ARGS=()

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Usage:
  scripts/start-from-source.sh [--worker-source DIR] [--worker-bin FILE]
                               [--setup-worker] [--] [NEMO ARG...]

Lance Nemo depuis ce checkout en utilisant éventuellement le worker faster-whisper
issu d'un checkout séparé. Les arguments placés après -- sont transmis à Nemo.

Options:
  --worker-source DIR  Dépôt source du worker (environnement .venv déjà préparé).
  --worker-bin FILE    Exécutable worker explicite ; prioritaire sur --worker-source.
  --setup-worker       Exécute scripts/setup-dev.sh dans le dépôt worker avant le lancement.
  -h, --help           Affiche cette aide.

Exemples:
  scripts/start-from-source.sh --worker-source ../nemo-faster-whisper-worker --setup-worker -- doctor
  scripts/start-from-source.sh --worker-source ../nemo-faster-whisper-worker -- transcribe recording.wav
  scripts/start-from-source.sh --worker-bin ~/.local/bin/nemo-faster-whisper-worker -- discover
USAGE
}

while (($#)); do
  case "$1" in
    --worker-source)
      (($# >= 2)) || fail "--worker-source exige un chemin"
      WORKER_SOURCE="$2"
      shift 2
      ;;
    --worker-bin)
      (($# >= 2)) || fail "--worker-bin exige un chemin"
      WORKER_BIN="$2"
      shift 2
      ;;
    --setup-worker)
      SETUP_WORKER=true
      shift
      ;;
    --)
      shift
      NEMO_ARGS=("$@")
      break
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "option inconnue : $1 (sépare les arguments Nemo avec --)"
      ;;
  esac
done

[[ -n "$WORKER_SOURCE" || "$SETUP_WORKER" == false ]] \
  || fail "--setup-worker nécessite --worker-source"
[[ -z "$WORKER_SOURCE" || -z "$WORKER_BIN" ]] \
  || fail "--worker-source et --worker-bin sont mutuellement exclusifs"

if [[ -n "$WORKER_SOURCE" ]]; then
  [[ -d "$WORKER_SOURCE" ]] || fail "dépôt worker introuvable : $WORKER_SOURCE"
  WORKER_SOURCE="$(cd -- "$WORKER_SOURCE" && pwd -P)"
  [[ -f "$WORKER_SOURCE/pyproject.toml" ]] || fail "pyproject.toml absent du dépôt worker"
  if [[ "$SETUP_WORKER" != true ]]; then
    [[ -s "$WORKER_SOURCE/uv.lock" ]] || fail "uv.lock absent ; utilise --setup-worker pour initialiser le dépôt"
  fi

  if [[ "$SETUP_WORKER" == true ]]; then
    [[ -x "$WORKER_SOURCE/scripts/setup-dev.sh" ]] \
      || fail "scripts/setup-dev.sh absent ou non exécutable dans le dépôt worker"
    "$WORKER_SOURCE/scripts/setup-dev.sh"
    [[ -s "$WORKER_SOURCE/uv.lock" ]] || fail "scripts/setup-dev.sh n'a pas produit un uv.lock valide"
  fi

  WORKER_BIN="$WORKER_SOURCE/.venv/bin/nemo-faster-whisper-worker"
  [[ -x "$WORKER_BIN" ]] || fail "worker de développement absent : $WORKER_BIN (utilise --setup-worker)"
fi

if [[ -n "$WORKER_BIN" ]]; then
  [[ -f "$WORKER_BIN" && -x "$WORKER_BIN" && ! -L "$WORKER_BIN" ]] \
    || fail "le worker doit être un fichier régulier exécutable non symbolique : $WORKER_BIN"
  WORKER_PARENT="$(cd -- "$(dirname -- "$WORKER_BIN")" && pwd -P)"
  WORKER_BIN="$WORKER_PARENT/$(basename -- "$WORKER_BIN")"
  "$WORKER_BIN" --version >/dev/null \
    || fail "le worker ne répond pas à --version"
  "$WORKER_BIN" --capabilities --json >/dev/null \
    || fail "le worker ne répond pas au contrat --capabilities --json"
  "$WORKER_BIN" --diagnostics --json >/dev/null \
    || fail "les diagnostics du worker signalent un runtime de développement incomplet"
  export NEMO_FASTER_WHISPER_WORKER_BIN="$WORKER_BIN"
  printf 'Worker faster-whisper source : %s\n' "$WORKER_BIN"
elif [[ -n "${NEMO_FASTER_WHISPER_WORKER_BIN:-}" ]]; then
  printf 'Worker faster-whisper explicite : %s\n' "$NEMO_FASTER_WHISPER_WORKER_BIN"
else
  printf 'Aucun override worker ; Nemo utilisera sa résolution normale.\n'
fi

# Le dossier d'appel est conservé : les chemins relatifs passés à Nemo restent ceux de l'utilisateur.
exec cargo run --manifest-path "$ROOT_DIR/Cargo.toml" --bin nemo -- ${NEMO_ARGS[@]+"${NEMO_ARGS[@]}"}
