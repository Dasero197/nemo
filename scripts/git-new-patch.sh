#!/usr/bin/env bash
set -Eeuo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <slug>" >&2
  exit 2
fi
SLUG="$1"
[[ "$SLUG" =~ ^[a-z0-9][a-z0-9-]*$ ]] || { echo "slug invalide (utilise a-z, 0-9 et tirets)" >&2; exit 2; }

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if ! git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "Dépôt Git absent. Initialisation de base requise (voir README.md)." >&2
  exit 1
fi
if [[ -n "$(git status --porcelain)" ]]; then
  echo "Arbre de travail non propre. Commit ou range les modifications avant le nouveau patch." >&2
  git status --short
  exit 1
fi
BRANCH="patch/$SLUG"
if git show-ref --verify --quiet "refs/heads/$BRANCH"; then
  echo "La branche existe déjà: $BRANCH" >&2
  exit 1
fi
git switch -c "$BRANCH"
printf 'Branche créée: %s\n' "$BRANCH"
