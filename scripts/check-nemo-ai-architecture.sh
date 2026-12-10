#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

command -v cargo >/dev/null 2>&1 || fail "cargo est requis pour vérifier l'autonomie de nemo-ai."
command -v python3 >/dev/null 2>&1 || fail "python3 est requis pour analyser le graphe Cargo."

AI_DIR="crates/nemo-ai"
[[ -f "$AI_DIR/Cargo.toml" ]] || fail "$AI_DIR/Cargo.toml introuvable."
[[ -d "$AI_DIR/src" ]] || fail "$AI_DIR/src introuvable."

printf '\n==> Frontière de dépendances de nemo-ai\n'
TREE_FILE="$(mktemp)"
trap 'rm -f -- "$TREE_FILE"' EXIT

cargo tree \
  --package nemo-ai \
  --all-features \
  --edges all \
  --target all \
  --prefix none > "$TREE_FILE" || fail "Impossible de construire le graphe de dépendances de nemo-ai."

python3 - "$TREE_FILE" <<'PY'
from pathlib import Path
import re
import sys

path = Path(sys.argv[1])
allowed_workspace_crates = {"nemo-ai", "nemo-config", "nemo-vault"}
workspace_crates: set[str] = set()
for line in path.read_text(encoding="utf-8").splitlines():
    fields = line.split()
    if fields and fields[0].startswith("nemo-"):
        workspace_crates.add(fields[0])

forbidden_packages = workspace_crates - allowed_workspace_crates
if forbidden_packages:
    print(
        "Crates Nemo non autorisées dans le graphe transitif de nemo-ai : "
        + ", ".join(sorted(forbidden_packages)),
        file=sys.stderr,
    )
    raise SystemExit(1)

print("Graphe Cargo autonome : seules nemo-config et nemo-vault sont utilisées côté Nemo.")

forbidden_modules = {name.replace("-", "_") for name in forbidden_packages}
# Garde explicite pour les noms architecturaux interdits, même si un import
# dormant n'apparaît pas dans le graphe résolu pour la configuration courante.
forbidden_modules.update(
    {"nemo_core", "nemo_llm", "nemo_app", "nemo_cli", "nemo_quiz", "nemo_domain"}
)
module_pattern = re.compile(r"\b(?:" + "|".join(sorted(forbidden_modules)) + r")\s*::")
core_error_pattern = re.compile(r"\bCoreError\b")
source_root = Path("crates/nemo-ai/src")
leaks: list[str] = []
for source in sorted(source_root.rglob("*.rs")):
    for line_number, line in enumerate(source.read_text(encoding="utf-8").splitlines(), 1):
        if module_pattern.search(line) or core_error_pattern.search(line):
            leaks.append(f"{source}:{line_number}: {line.strip()}")

if leaks:
    print("Imports/références Rust vers une crate interdite ou CoreError :", file=sys.stderr)
    print("\n".join(leaks), file=sys.stderr)
    raise SystemExit(1)

print("Sources Rust propres : aucune référence à une crate interdite ni à CoreError.")
PY

printf '\n==> Compilation isolée de nemo-ai\n'
cargo check --package nemo-ai --all-targets --all-features

printf '\nAutonomie de nemo-ai vérifiée.\n'
