#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
REPORT="${1:-patch-report.txt}"

{
  echo "NEMO PATCH REPORT"
  echo "Generated: $(date --iso-8601=seconds 2>/dev/null || date)"
  echo
  echo "## Toolchain"
  for cmd in git rustc cargo rustfmt; do
    if command -v "$cmd" >/dev/null 2>&1; then "$cmd" --version 2>&1 | head -n 1; else echo "$cmd: ABSENT"; fi
  done
  if cargo clippy --version >/dev/null 2>&1; then cargo clippy --version; else echo "clippy: ABSENT"; fi
  echo
  echo "## Git status"
  git status --short --branch 2>&1 || true
  echo
  echo "## Last commit"
  git log -1 --oneline --decorate 2>&1 || true
  echo
  echo "## Diff check"
  git diff --check 2>&1 || true
  echo
  echo "## Diff stat"
  git diff --stat 2>&1 || true
  echo
  echo "## Tracked/untracked summary"
  git status --short 2>&1 || true
  echo
  echo "## Cargo metadata"
  cargo metadata --no-deps --format-version 1 2>&1 | python3 -c 'import json,sys; d=json.load(sys.stdin); print("workspace:", d.get("workspace_root")); print("packages:", ", ".join(p["name"] for p in d.get("packages", [])))' 2>&1 || true
} | tee "$REPORT"

printf '\nRapport écrit dans: %s\n' "$REPORT"
