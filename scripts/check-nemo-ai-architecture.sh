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
allowed_workspace_crates = {"nemo-ai", "nemo-config", "nemo-fs", "nemo-redact", "nemo-vault"}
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

print("Graphe Cargo autonome : seules nemo-config, nemo-fs, nemo-redact et nemo-vault sont utilisées côté Nemo.")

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

printf '\n==> Consommateurs : toute IA passe par nemo-ai\n'
python3 - <<'PY'
from pathlib import Path
import re
import sys

# Hors de nemo-ai, aucune crate ne construit ni n'enveloppe elle-même un accès
# fournisseur : elle obtient une route ou un moteur de nemo-ai.
bypass = re.compile(
    r"\b(?:nemo_llm|ProviderAdapter|FallbackProvider|RetryingProvider|"
    r"QuotaManagedProvider|ManagedProvider|ProviderRuntimeManager|ProviderRoute)\b"
)
leaks: list[str] = []
if Path("crates/nemo-llm").exists():
    leaks.append("crates/nemo-llm : l'ancienne infrastructure IA ne doit plus exister")
for manifest in sorted(Path("crates").glob("*/Cargo.toml")):
    if re.search(r"^nemo-llm\b", manifest.read_text(encoding="utf-8"), re.MULTILINE):
        leaks.append(f"{manifest}: dépendance à nemo-llm")
for source in sorted(Path("crates").glob("*/src/**/*.rs")):
    if source.parts[1] == "nemo-ai":
        continue
    for line_number, line in enumerate(source.read_text(encoding="utf-8").splitlines(), 1):
        if bypass.search(line):
            leaks.append(f"{source}:{line_number}: {line.strip()}")

# Hors de nemo-ai, le code de production n'appelle jamais un fournisseur
# directement ni l'ancien registre d'opérations : toute exécution passe par
# `AiRoute::execute` (stratégie, budgets, checkpoints, reprise, usage). Les
# fournisseurs simulés des tests implémentent `generate_structured`, ils ne
# l'appellent pas ; le code après le premier `#[cfg(test)]` est ignoré, comme les
# fichiers de test et ceux rangés dans un dossier de tests (`…_tests/support.rs`).
direct_call = re.compile(r"\.generate_structured\s*\(|\bAiOperationStore\b")
for source in sorted(Path("crates").glob("*/src/**/*.rs")):
    in_test_directory = any(part.endswith("tests") for part in source.parts[3:-1])
    if source.parts[1] == "nemo-ai" or "tests" in source.stem or in_test_directory:
        continue
    for line_number, line in enumerate(source.read_text(encoding="utf-8").splitlines(), 1):
        if line.startswith("#[cfg(test)]"):
            break
        if direct_call.search(line):
            leaks.append(f"{source}:{line_number}: {line.strip()}")

if leaks:
    print("Accès IA hors de nemo-ai :", file=sys.stderr)
    print("\n".join(leaks), file=sys.stderr)
    raise SystemExit(1)

print("Consommateurs propres : aucun adaptateur, runtime ni appel fournisseur direct hors de nemo-ai.")
PY

printf '\n==> Compilation isolée de nemo-ai\n'
cargo check --package nemo-ai --all-targets --all-features

printf '\nAutonomie de nemo-ai vérifiée.\n'
