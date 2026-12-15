#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
DRY_RUN=false
SKIP_LOCK=false
NEW_VERSION_RAW=""

usage() {
  cat <<'EOF'
Usage: scripts/bump-version.sh [options] <nouvelle-version>

Met à jour automatiquement la version de Nemo dans le workspace Cargo,
Cargo.lock, les scripts de test et les références de version courante
(README.md, docs/README.md, docs/installation.md, CHANGELOG.md).

Options:
  --dry-run    Affiche les modifications prévues sans écrire sur disque.
  --no-lock    Ne met pas à jour Cargo.lock via cargo.
  -h, --help   Affiche cette aide.

Exemples:
  scripts/bump-version.sh 0.2.2
  scripts/bump-version.sh v0.3.0 --dry-run
EOF
}

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

while (($#)); do
  case "$1" in
    --dry-run)
      DRY_RUN=true
      ;;
    --no-lock)
      SKIP_LOCK=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      fail "option inconnue : $1"
      ;;
    *)
      if [[ -n "$NEW_VERSION_RAW" ]]; then
        fail "un seul numéro de version est attendu (reçu : $NEW_VERSION_RAW et $1)"
      fi
      NEW_VERSION_RAW="$1"
      ;;
  esac
  shift
done

[[ -n "$NEW_VERSION_RAW" ]] || {
  usage >&2
  exit 1
}

NEW_VERSION="${NEW_VERSION_RAW#v}"
if [[ ! "$NEW_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  fail "version SemVer invalide : $NEW_VERSION_RAW (attendu : X.Y.Z)"
fi

cd "$ROOT_DIR"
[[ -f Cargo.toml ]] || fail "Cargo.toml introuvable à la racine : $ROOT_DIR"

CURRENT_VERSION="$(python3 - <<'PY'
import re, pathlib
text = pathlib.Path("Cargo.toml").read_text(encoding="utf-8")
m = re.search(r'(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"', text)
if not m:
    raise SystemExit(1)
print(m.group(1))
PY
)" || fail "impossible de lire [workspace.package].version dans Cargo.toml"

if [[ "$CURRENT_VERSION" == "$NEW_VERSION" ]]; then
  printf 'Le workspace est déjà en version %s.\n' "$NEW_VERSION"
fi

TODAY="$(date +%Y-%m-%d)"
printf 'Bump de version : %s -> %s (dry-run=%s)\n' "$CURRENT_VERSION" "$NEW_VERSION" "$DRY_RUN"

python3 - "$CURRENT_VERSION" "$NEW_VERSION" "$TODAY" "$DRY_RUN" <<'PY'
import pathlib
import re
import sys

cur_ver, new_ver, today, dry_run_str = sys.argv[1:5]
dry_run = dry_run_str == "true"
changed_files = []

def write_if_changed(path: pathlib.Path, new_text: str, label: str) -> None:
    old_text = path.read_text(encoding="utf-8")
    if old_text == new_text:
        return
    changed_files.append((str(path), label))
    if not dry_run:
        path.write_text(new_text, encoding="utf-8")

# 1. Workspace Cargo.toml
root_cargo = pathlib.Path("Cargo.toml")
text = root_cargo.read_text(encoding="utf-8")
updated = re.sub(
    r'(?ms)(^\[workspace\.package\].*?^version\s*=\s*")' + re.escape(cur_ver) + r'(")',
    rf'\g<1>{new_ver}\g<2>',
    text,
    count=1,
)
write_if_changed(root_cargo, updated, "[workspace.package].version")

# 2. Tous les Cargo.toml des crates (y compris futurs crates qui n'utiliseraient pas version.workspace = true)
for crate_cargo in sorted(pathlib.Path("crates").glob("**/Cargo.toml")):
    ctext = crate_cargo.read_text(encoding="utf-8")
    if re.search(r'(?m)^version\.workspace\s*=\s*true\b', ctext):
        continue
    cupdated = re.sub(
        r'(?m)(^version\s*=\s*")' + re.escape(cur_ver) + r'(")',
        rf'\g<1>{new_ver}\g<2>',
        ctext,
        count=1,
    )
    write_if_changed(crate_cargo, cupdated, "crate Cargo.toml version")

# 3. README.md (version courante, commande --version, tableau des notes de publication)
readme = pathlib.Path("README.md")
if readme.is_file():
    rtext = readme.read_text(encoding="utf-8")
    rupdated = rtext
    rupdated = rupdated.replace(
        f"est en version `{cur_ver}`",
        f"est en version `{new_ver}`",
    )
    rupdated = rupdated.replace(
        f"--version v{cur_ver}",
        f"--version v{new_ver}",
    )
    release_row = f"| [docs/releases/v{new_ver}.md](./docs/releases/v{new_ver}.md) | Notes de publication de la version {new_ver} |"
    cur_row = f"| [docs/releases/v{cur_ver}.md](./docs/releases/v{cur_ver}.md) | Notes de publication de la version {cur_ver} |"
    if release_row not in rupdated and cur_row in rupdated:
        rupdated = rupdated.replace(cur_row, f"{release_row}\n{cur_row}", 1)
    write_if_changed(readme, rupdated, "version courante et lien release")

# 3b. docs/installation.md (exemple d'installation d'une version précise)
install_doc = pathlib.Path("docs/installation.md")
if install_doc.is_file():
    itext = install_doc.read_text(encoding="utf-8")
    write_if_changed(
        install_doc,
        itext.replace(f"--version v{cur_ver}", f"--version v{new_ver}"),
        "exemple de version d'installation",
    )

# 4. docs/README.md (index des notes de publication)
docs_readme = pathlib.Path("docs/README.md")
if docs_readme.is_file():
    dtext = docs_readme.read_text(encoding="utf-8")
    new_entry = f"- [Notes de publication {new_ver}](./releases/v{new_ver}.md)"
    cur_entry = f"- [Notes de publication {cur_ver}](./releases/v{cur_ver}.md)"
    if new_entry not in dtext and cur_entry in dtext:
        dupdated = dtext.replace(cur_entry, f"{new_entry}\n{cur_entry}", 1)
        write_if_changed(docs_readme, dupdated, "index des notes de publication")

# 5. CHANGELOG.md (promotion de ## [Unreleased] si présente)
changelog = pathlib.Path("CHANGELOG.md")
if changelog.is_file():
    chtext = changelog.read_text(encoding="utf-8")
    if re.search(r'(?m)^## \[Unreleased\]\s*$', chtext) and f"## [{new_ver}]" not in chtext:
        chupdated = re.sub(
            r'(?m)^## \[Unreleased\]\s*$',
            f"## [{new_ver}] — {today}",
            chtext,
            count=1,
        )
        write_if_changed(changelog, chupdated, f"promotion Unreleased -> [{new_ver}]")

# 6. Scripts de test (ex. scripts/test-dependency-lab.sh) qui vérifient "Nemo <version>"
for script in sorted(pathlib.Path("scripts").glob("*.sh")):
    stext = script.read_text(encoding="utf-8")
    supdated = stext.replace(f"Nemo {cur_ver}", f"Nemo {new_ver}")
    write_if_changed(script, supdated, "assertion version script")

if changed_files:
    print("Fichiers mis à jour :")
    for path, label in changed_files:
        print(f"  - {path} ({label})")
else:
    print("Aucune modification textuelle requise.")

release_notes = pathlib.Path(f"docs/releases/v{new_ver}.md")
if not release_notes.exists():
    print(f"\nRAPPEL : crée les notes de publication dans {release_notes}")
PY

if [[ "$DRY_RUN" == false && "$SKIP_LOCK" == false ]]; then
  if command -v cargo >/dev/null 2>&1; then
    printf 'Mise à jour de Cargo.lock via cargo check --workspace --offline...\n'
    cargo check --workspace --offline >/dev/null
  else
    printf 'ATTENTION: cargo introuvable, Cargo.lock non régénéré.\n' >&2
  fi
fi
