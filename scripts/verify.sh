#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

section() { printf '\n\033[1;34m==> %s\033[0m\n' "$*"; }
fail() { printf '\nERREUR: %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null 2>&1 || fail "cargo introuvable ; installe Rust stable et relance scripts/bootstrap-check.sh"
command -v rustfmt >/dev/null 2>&1 || fail "rustfmt introuvable ; rustup component add rustfmt"
cargo clippy --version >/dev/null 2>&1 || fail "Clippy introuvable ; rustup component add clippy"

if [[ ! -f Cargo.lock ]]; then
  section "Génération initiale de Cargo.lock"
  cargo generate-lockfile
fi

section "Contrat de sortie CLI"
./scripts/check-cli-renderer.sh

section "Contrat d'observabilité applicative"
./scripts/check-observability.sh

if [[ "${NEMO_SKIP_FORMAT:-0}" == "1" ]]; then
  section "Format Rust (différé jusqu'à la fin du développement)"
else
  section "Format Rust"
  cargo fmt --all -- --check
fi

section "Vérification workspace"
cargo check --workspace --all-targets --all-features

section "Clippy strict"
cargo clippy --workspace --all-targets --all-features -- -D warnings

section "Tests workspace"
cargo test --workspace --all-features

section "Documentation Rust"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features

section "Vérification diff"
if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  git diff --check || fail "git diff --check a échoué"
else
  printf 'Dépôt Git non initialisé : contrôle du diff reporté après git init.\n'
fi

printf '\n\033[1;32mTous les contrôles Rust ont réussi.\033[0m\n'
