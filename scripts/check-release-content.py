#!/usr/bin/env python3
"""Contrôle le contenu d'une release Nemo avant le tag.

Usage : scripts/check-release-content.py <version>

Vérifie, depuis la racine du dépôt :
- les notes docs/releases/v<version>.md, publiées telles quelles par le workflow
  de release : titre « # Nemo v<version> », texte non vide, aucun marqueur à
  remplacer ni section interne, liens relatifs réécrivables et valides ;
- l'entrée [<version>] du changelog : en tête, datée, non vide (une date qui
  n'est pas celle du jour donne un avertissement) ;
- les mentions de version tenues par scripts/bump-version.sh ;
- les liens relatifs et ancres de README.md et docs/*.md.

Code de sortie 1 si une erreur est trouvée. Utilisé par prepare-release.sh et
par le workflow de release au push d'un tag.
"""

from __future__ import annotations

import datetime
import pathlib
import re
import sys

LINK = re.compile(r"\]\(([^)\s]+)\)")
URL = re.compile(r"^[a-z][a-z0-9+.-]*:")
CODE_BLOCK = re.compile(r"(?ms)^```.*?^```")


def slug(heading: str) -> str:
    text = re.sub(r"[`*]", "", heading.strip().lower())
    return "".join("-" if ch == " " else ch for ch in text if ch.isalnum() or ch in "-_ ")


def anchors(path: pathlib.Path) -> set[str]:
    found: set[str] = set()
    counts: dict[str, int] = {}
    in_code = False
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("```"):
            in_code = not in_code
            continue
        match = None if in_code else re.match(r"^#{1,6} (.*)$", line)
        if match:
            base = slug(match.group(1))
            seen = counts.get(base, 0)
            counts[base] = seen + 1
            found.add(base if seen == 0 else f"{base}-{seen}")
    return found


def check_links(path: pathlib.Path, errors: list[str]) -> None:
    text = CODE_BLOCK.sub("", path.read_text(encoding="utf-8"))
    for target in LINK.findall(text):
        if URL.match(target):
            continue
        file_part, _, anchor = target.partition("#")
        dest = (path.parent / file_part).resolve() if file_part else path.resolve()
        if file_part and not dest.exists():
            errors.append(f"{path} : lien vers un fichier absent : {target}")
            continue
        if anchor and dest.suffix == ".md" and anchor not in anchors(dest):
            errors.append(f"{path} : ancre introuvable : {target}")


def check_notes(version: str, errors: list[str], infos: list[str]) -> None:
    path = pathlib.Path(f"docs/releases/v{version}.md")
    if not path.is_file():
        errors.append(f"notes de release absentes : {path}")
        return
    before = len(errors)
    notes = path.read_text(encoding="utf-8")
    lines = notes.splitlines()
    first = next((line for line in lines if line.strip()), "")
    if first != f"# Nemo v{version}":
        errors.append(
            f"{path} : la première ligne doit être « # Nemo v{version} » "
            f"(remplacée par le titre de la release), trouvé « {first} »"
        )
    body = [line for line in lines if line.strip() and line != first]
    if len(body) < 5:
        errors.append(f"{path} : texte de release presque vide")
    for marker in re.findall(r"\b(?:TODO|TBD|FIXME|XXX)\b|[Àà] compléter", notes):
        errors.append(f"{path} : marqueur à remplacer : {marker}")
    if re.search(r"(?m)^#+ .*[Vv]érification avant publication", notes):
        errors.append(f"{path} : section interne « Vérification avant publication » (le texte est publié tel quel)")
    for target in LINK.findall(CODE_BLOCK.sub("", notes)):
        if not URL.match(target) and not target.startswith("../"):
            errors.append(f"{path} : lien relatif « {target} » non réécrit vers le tag (utiliser ../ ou une URL)")
    check_links(path, errors)
    if len(errors) == before:
        infos.append(f"Notes {path} : {len(body)} lignes, titre et liens vérifiés")


def check_changelog(version: str, errors: list[str], warnings: list[str], infos: list[str]) -> None:
    changelog = pathlib.Path("CHANGELOG.md").read_text(encoding="utf-8")
    sections = re.findall(r"(?m)^## \[([^\]]+)\](.*)$", changelog)
    if not sections or sections[0][0] != version:
        found = sections[0][0] if sections else "aucune"
        errors.append(
            f"CHANGELOG.md : la première section doit être [{version}] (trouvé [{found}]) ; "
            "aucune section « Non publié » ne doit rester au-dessus"
        )
        return
    date_match = re.search(r"(\d{4}-\d{2}-\d{2})", sections[0][1])
    if not date_match:
        errors.append(f"CHANGELOG.md : l'entrée [{version}] n'a pas de date AAAA-MM-JJ")
    else:
        try:
            entry_date = datetime.date.fromisoformat(date_match.group(1))
        except ValueError:
            errors.append(f"CHANGELOG.md : date invalide pour [{version}] : {date_match.group(1)}")
        else:
            today = datetime.date.today()
            if entry_date != today:
                warnings.append(
                    f"CHANGELOG.md : [{version}] est daté du {entry_date}, pas d'aujourd'hui ({today}) ; "
                    "mets la date du jour de la release"
                )
    entry = changelog.split(f"## [{version}]", 1)[1].split("\n## [", 1)[0]
    if len(entry.strip().splitlines()) < 3:
        errors.append(f"CHANGELOG.md : l'entrée [{version}] est vide")
    else:
        infos.append(f"CHANGELOG.md : entrée [{version}] en tête")


def check_version_mentions(version: str, errors: list[str], infos: list[str]) -> None:
    before = len(errors)
    for path, needle in (
        ("README.md", f"est en version `{version}`"),
        ("docs/installation.md", f"--version v{version}"),
        ("docs/README.md", f"(./releases/v{version}.md)"),
    ):
        if needle not in pathlib.Path(path).read_text(encoding="utf-8"):
            errors.append(
                f"{path} : mention de version absente ou périmée "
                f"(attendu « {needle} » ; voir scripts/bump-version.sh)"
            )
    if len(errors) == before:
        infos.append("Mentions de version (README, installation, index des notes) à jour")


def main() -> int:
    if len(sys.argv) != 2 or not re.fullmatch(r"\d+\.\d+\.\d+", sys.argv[1]):
        print("Usage : scripts/check-release-content.py <version X.Y.Z>", file=sys.stderr)
        return 2
    version = sys.argv[1]
    errors: list[str] = []
    warnings: list[str] = []
    infos: list[str] = []

    check_notes(version, errors, infos)
    check_changelog(version, errors, warnings, infos)
    check_version_mentions(version, errors, infos)
    before = len(errors)
    for path in [pathlib.Path("README.md"), *sorted(pathlib.Path("docs").glob("*.md"))]:
        check_links(path, errors)
    if len(errors) == before:
        infos.append("Liens et ancres de README.md et docs/*.md vérifiés")

    for message in infos:
        print(f"  {message}")
    for message in warnings:
        print(f"ATTENTION: {message}", file=sys.stderr)
    for message in errors:
        print(f"  ✗ {message}", file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
