#!/usr/bin/env bash
# Refuse les nouvelles créations directes de fichiers ou dossiers hors de
# `nemo-fs` (hors tests). Tout ce que Nemo crée passe par les helpers privés
# de `nemo-fs` (`create_dir_private`, `create_dir_all_private`,
# `private_create_new`, `write_atomic`), ou fixe explicitement `mode(0o600)`
# (ou `0o700`) via `OpenOptionsExt`. Les seuls sites existants vérifiés sont
# listés ci-dessous avec leur raison et leur nombre d'occurrences : la liste ne
# peut que rétrécir.
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

command -v python3 >/dev/null 2>&1 || {
  printf 'ERREUR: python3 est requis pour vérifier les créations privées.\n' >&2
  exit 1
}

python3 -I - <<'PY'
from pathlib import Path
import re
import sys

CREATE_PATTERN = re.compile(
    r"\b(?:File::create|(?:std::)?fs::create_dir(?:_all)?|tempfile::(?:tempdir|Builder|NamedTempFile))\("
)
TEST_CFG_PATTERN = re.compile(r"^#\[cfg\(.*\btest\b.*\)\]\s*$")
OPEN_OPTIONS_PATTERN = re.compile(r"\bOpenOptions::new\(")
CREATE_FLAG_PATTERN = re.compile(r"\.create(?:_new)?\s*\(\s*true\s*\)")

# Exceptions motivées (la liste ne peut que rétrécir).
ALLOWED: dict[str, tuple[int, str]] = {}

def strip_cfg_test(lines: list[str]) -> list[tuple[int, str]]:
    """Conserve uniquement les lignes hors blocs #[cfg(... test ...)]."""
    out: list[tuple[int, str]] = []
    i = 0
    while i < len(lines):
        stripped = lines[i].strip()
        if TEST_CFG_PATTERN.match(stripped):
            j = i + 1
            while j < len(lines) and (lines[j].strip() == "" or lines[j].strip().startswith("#[")):
                j += 1
            if j < len(lines) and "{" in lines[j]:
                depth = 0
                while j < len(lines):
                    code = lines[j].split("//", 1)[0]
                    depth += code.count("{") - code.count("}")
                    j += 1
                    if depth <= 0:
                        break
                i = j
                continue
            if j < len(lines) and lines[j].strip().endswith(";"):
                i = j + 1
                continue
        out.append((i + 1, lines[i]))
        i += 1
    return out

found: dict[str, list[int]] = {}
for path in sorted(Path("crates").rglob("*.rs")):
    relative = path.as_posix()
    if (
        relative.startswith("crates/nemo-fs/")
        or "/tests/" in relative
        or relative.endswith("/tests.rs")
        or relative.endswith("_tests.rs")
        or relative.endswith("_test.rs")
        or "digest_context_tests/" in relative
    ):
        continue
    raw_lines = path.read_text(encoding="utf-8").splitlines()
    lines = strip_cfg_test(raw_lines)
    for idx, (number, line) in enumerate(lines):
        code = line.split("//", 1)[0]
        if CREATE_PATTERN.search(code):
            found.setdefault(relative, []).append(number)
        elif OPEN_OPTIONS_PATTERN.search(code):
            window = "\n".join(l.split("//", 1)[0] for _, l in lines[idx : idx + 15])
            if CREATE_FLAG_PATTERN.search(window) and ".mode(" not in window:
                found.setdefault(relative, []).append(number)

errors = []
for relative, lines in found.items():
    allowed = ALLOWED.get(relative)
    where = ", ".join(f"{relative}:{line}" for line in lines)
    if allowed is None:
        errors.append(
            f"création directe hors de nemo-fs : {where}\n"
            "  passe par nemo_fs::create_dir_private / create_dir_all_private / private_create_new / write_atomic (ou mode(0o600) explicite)"
        )
    elif len(lines) > allowed[0]:
        errors.append(
            f"nombre d'occurrences accru dans {relative} ({len(lines)} > {allowed[0]}) : {where}"
        )

for relative, (expected, _) in ALLOWED.items():
    actual = len(found.get(relative, []))
    if actual < expected:
        errors.append(
            f"exception devenue trop large dans {relative} ({actual} < {expected}) : mets à jour scripts/check-private-writes.sh"
        )

if errors:
    print("ERREUR: vérifications de créations privées en échec :", file=sys.stderr)
    for error in errors:
        print(f"- {error}", file=sys.stderr)
    sys.exit(1)

print("Créations privées : OK")
PY
