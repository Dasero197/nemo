#!/usr/bin/env bash
set -Eeuo pipefail

fail() {
  printf 'ERREUR installation locale Nemo : %s\n' "$*" >&2
  exit 1
}

(($# == 1)) || fail 'usage : nemo-lab-install-local PATH_TO_BUNDLE.tar.gz'
BUNDLE="$1"
[[ -f "$BUNDLE" && ! -L "$BUNDLE" ]] || fail "archive locale introuvable ou invalide : $BUNDLE"

for tool in tar install mktemp mkdir mv rm awk; do
  command -v "$tool" >/dev/null 2>&1 || fail "outil requis absent : $tool"
done

# Refuse les chemins absolus et les segments '..' avant extraction.
if ! tar -tzf "$BUNDLE" | awk '
  BEGIN { bad = 0 }
  /^\// { bad = 1 }
  /(^|\/)\.\.(\/|$)/ { bad = 1 }
  !/^nemo\// { bad = 1 }
  END { exit bad }
'; then
  fail 'archive locale contenant un chemin inattendu ou dangereux'
fi

STAGE_ROOT="${XDG_CACHE_HOME:-$HOME/.cache}"
mkdir -p "$STAGE_ROOT"
STAGE_DIR="$(mktemp -d "$STAGE_ROOT/nemo-local-install.XXXXXX")"
cleanup() {
  rm -rf -- "$STAGE_DIR"
}
trap cleanup EXIT

tar -xzf "$BUNDLE" -C "$STAGE_DIR"
SOURCE_DIR="$STAGE_DIR/nemo"
BINARY="$SOURCE_DIR/nemo"
DEFAULTS="$SOURCE_DIR/config/defaults.json"

[[ -f "$BINARY" && ! -L "$BINARY" ]] || fail 'binaire nemo absent de l’archive'
[[ -f "$DEFAULTS" && ! -L "$DEFAULTS" ]] || fail 'config/defaults.json absent de l’archive'

INSTALL_DIR="$HOME/.local/bin"
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/nemo"
mkdir -p "$INSTALL_DIR" "$DATA_DIR"

install -m 0755 "$BINARY" "$INSTALL_DIR/.nemo-local.tmp"
mv -f -- "$INSTALL_DIR/.nemo-local.tmp" "$INSTALL_DIR/nemo"
install -m 0644 "$DEFAULTS" "$DATA_DIR/.defaults-local.tmp"
mv -f -- "$DATA_DIR/.defaults-local.tmp" "$DATA_DIR/defaults.json"

if [[ -f "$SOURCE_DIR/BUILD-INFO.txt" ]]; then
  install -m 0644 "$SOURCE_DIR/BUILD-INFO.txt" "$DATA_DIR/local-build-info.txt"
fi

printf 'Nemo local installé : %s\n' "$INSTALL_DIR/nemo"
"$INSTALL_DIR/nemo" --version
