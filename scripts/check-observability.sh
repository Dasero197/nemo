#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

command -v python3 >/dev/null 2>&1 || {
  printf 'ERREUR: python3 est requis pour vérifier les frontières de journalisation.\n' >&2
  exit 1
}

python3 - <<'PY'
from pathlib import Path
import re
import sys

root = Path("crates/nemo-app/src/service")
pattern = re.compile(
    r"^\s*pub(?:\([^)]*\))?\s+(?:async\s+)?fn\s+"
    r"([A-Za-z0-9_]+_use_case(?:_with_[A-Za-z0-9_]+)?)\s*\("
)


def instrumented_before(
    lines: list[str], declaration_index: int, operation: str | None = None
) -> bool:
    # L'attribut peut être reformaté sur plusieurs lignes par rustfmt.
    start = declaration_index - 1
    while start >= 0 and not lines[start].strip():
        start -= 1
    if start < 0:
        return False

    attribute_lines = []
    cursor = start
    while cursor >= 0 and len(attribute_lines) < 8:
        line = lines[cursor].strip()
        attribute_lines.append(line)
        if line.startswith("#[tracing::instrument"):
            attribute = " ".join(reversed(attribute_lines))
            return (
                "skip_all" in attribute
                and "fields(" in attribute
                and re.search(r"\boperation\s*=", attribute) is not None
                and (operation is None or f'operation = "{operation}"' in attribute)
                and attribute.rstrip().endswith(")]")
            )
        if line.startswith("pub ") or line.startswith("pub(") or line.startswith("fn "):
            break
        cursor -= 1
    return False


checked = 0
missing = []
for path in sorted(root.rglob("*.rs")):
    lines = path.read_text(encoding="utf-8").splitlines()
    for index, line in enumerate(lines):
        match = pattern.match(line)
        if not match:
            continue
        checked += 1
        if not instrumented_before(lines, index):
            missing.append(f"{path}:{index + 1}: {match.group(1)}")

web_root = Path("crates/nemo-web/src")
web_functions = {
    "quiz.rs": {
        "run_quiz_web": "web.quiz.start",
        "get_quiz": "web.quiz.read",
        "submit_answer": "web.quiz.answer",
    },
    "upload.rs": {
        "receive_file_over_lan": "web.upload.start",
        "receive_upload": "web.upload.receive",
    },
}
for module_name, functions in web_functions.items():
    web_file = web_root / module_name
    if not web_file.is_file():
        missing.append(f"{web_file}: module absent")
        continue

    web_lines = web_file.read_text(encoding="utf-8").splitlines()
    for function_name, operation in functions.items():
        declaration = re.compile(
            rf"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+{re.escape(function_name)}\s*\("
        )
        indexes = [index for index, line in enumerate(web_lines) if declaration.match(line)]
        if len(indexes) != 1 or not instrumented_before(web_lines, indexes[0], operation):
            missing.append(f"{web_file}: {function_name} (operation={operation})")

web_function_count = sum(len(functions) for functions in web_functions.values())

if missing:
    print("Cas d'utilisation sans span instrumenté (ou sans skip_all) :", file=sys.stderr)
    print("\n".join(missing), file=sys.stderr)
    sys.exit(1)

if checked == 0:
    print("Aucun cas d'utilisation NemoApp détecté ; vérification invalide.", file=sys.stderr)
    sys.exit(1)

print(
    f"Observabilité vérifiée : {checked} entrées de cas d'utilisation NemoApp et "
    f"{web_function_count} frontières Web ont un span skip_all."
)
PY
