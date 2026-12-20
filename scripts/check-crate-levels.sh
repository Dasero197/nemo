#!/usr/bin/env bash
# Vérifie le graphe des crates Nemo : une crate ne dépend jamais d'une crate d'un niveau
# supérieur, et une primitive ne dépend d'aucune autre crate Nemo que des primitives.
# Les niveaux sont ceux de docs/architecture.md ; une nouvelle crate doit y être rangée
# ici avant de pouvoir passer la vérification.
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

command -v python3 >/dev/null 2>&1 || {
  printf 'ERREUR: python3 introuvable\n' >&2
  exit 1
}

cargo metadata --no-deps --format-version 1 --offline | python3 -c '
import json
import sys

LEVELS = {
    # 0 — primitives : aucune connaissance du métier.
    "nemo-config": 0, "nemo-redact": 0, "nemo-search": 0, "nemo-shutdown": 0,
    "nemo-notify": 0, "nemo-package": 0, "nemo-vault": 0, "nemo-deps": 0,
    "nemo-fs": 0,
    # 1 — modèle métier.
    "nemo-domain": 1, "nemo-quiz": 1,
    # 2 — ports et moteurs.
    "nemo-core": 2, "nemo-ai": 2, "nemo-media": 2, "nemo-asr": 2, "nemo-docs": 2,
    "nemo-export": 2, "nemo-store": 2, "nemo-onboarding": 2,
    # 3 — adaptateurs d’entrée.
    "nemo-app": 3, "nemo-cli": 3, "nemo-web": 3,
}
NAMES = ["primitive", "modèle métier", "ports et moteurs", "adaptateur d’entrée"]

metadata = json.load(sys.stdin)
members = {package["name"] for package in metadata["packages"]}
problems = []
for name in sorted(members - LEVELS.keys()):
    problems.append(f"{name} : crate sans niveau ; range-la dans scripts/check-crate-levels.sh et docs/architecture.md")
for name in sorted(LEVELS.keys() - members):
    problems.append(f"{name} : niveau déclaré pour une crate absente du workspace")

for package in sorted(metadata["packages"], key=lambda package: package["name"]):
    name = package["name"]
    if name not in LEVELS:
        continue
    level = LEVELS[name]
    for dependency in package["dependencies"]:
        target = dependency["name"]
        if target not in members or target not in LEVELS:
            continue
        kind = dependency["kind"] or "normal"
        target_level = LEVELS[target]
        if target_level > level or (level == 0 and target_level != 0):
            problems.append(
                f"{name} ({NAMES[level]}) dépend de {target} ({NAMES[target_level]}) [{kind}]"
            )

if problems:
    print("Graphe des crates non conforme :", file=sys.stderr)
    print("\n".join(problems), file=sys.stderr)
    raise SystemExit(1)
print(f"Niveaux des crates vérifiés : {len(members)} crates, aucune dépendance vers un niveau supérieur.")
'
