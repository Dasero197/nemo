#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

fail() { printf 'ERREUR: %s\n' "$*" >&2; exit 1; }
warn() { printf 'ATTENTION: %s\n' "$*" >&2; }

for command_name in git rustc cargo rustfmt; do
  command -v "$command_name" >/dev/null 2>&1 || fail "commande requise absente: $command_name"
done

printf '%-18s %s\n' "Git" "$(git --version)"
printf '%-18s %s\n' "Rust" "$(rustc --version)"
printf '%-18s %s\n' "Cargo" "$(cargo --version)"
printf '%-18s %s\n' "Rustfmt" "$(rustfmt --version)"

if cargo clippy --version >/dev/null 2>&1; then
  printf '%-18s %s\n' "Clippy" "$(cargo clippy --version)"
else
  warn "composant Clippy absent ; exécute: rustup component add clippy"
fi

if [[ "$(uname -s)" != "Linux" ]]; then
  warn "la plateforme cible principale est Ubuntu/Linux ; plateforme détectée: $(uname -s)"
fi

if [[ "$(uname -s)" == "Linux" ]]; then
  if command -v pkg-config >/dev/null 2>&1 && pkg-config --exists alsa; then
    printf '%-18s %s\n' "ALSA dev" "$(pkg-config --modversion alsa)"
  else
    warn "en-têtes ALSA absents ; CPAL ne compilera pas. Ubuntu : sudo apt install libasound2-dev ; Fedora : sudo dnf install alsa-lib-devel"
  fi
fi

if [[ ! -f Cargo.lock ]]; then
  warn "Cargo.lock absent : exécuter `cargo generate-lockfile` puis committer le fichier"
fi

printf '\nBootstrap Rust détecté. Les outils spécialisés des phases ultérieures ne sont pas requis.\n'
