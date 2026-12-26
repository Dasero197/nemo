#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

fail() { printf 'ERREUR: %s\n' "$*" >&2; exit 1; }

guarded=(
  crates/nemo-app/src/service/pdf_extraction.rs
  crates/nemo-app/src/service/audio/inspect.rs
  crates/nemo-app/src/service/audio/normalize.rs
  crates/nemo-app/src/service/digest_sources.rs
  crates/nemo-app/src/service/exchange/documents.rs
)
for file in "${guarded[@]}"; do
  grep -Eq 'original_for\(' "$file" || fail "$file doit passer par original_for"
  if grep -En 'resolve_relative\(&material\.stored_path\)' "$file"; then
    fail "$file résout directement le chemin d'un original"
  fi
done

open_handler=crates/nemo-cli/src/cli/handlers/open.rs
grep -Eq 'resolve_material_original_path\(' "$open_handler" \
  || fail "$open_handler doit utiliser resolve_material_original_path"
if grep -En 'resolve_relative\(&material\.stored_path\)' "$open_handler"; then
  fail "$open_handler résout directement le chemin d'un original"
fi

printf 'Accès aux originaux centralisés : OK\n'
