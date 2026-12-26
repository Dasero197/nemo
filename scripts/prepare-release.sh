#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
STARTED_AT="$(date +%s)"
REQUIRE_CLEAN=false
TEMP_DIR=""

section() {
  printf '\n\033[1;34m==> %s\033[0m\n' "$*"
}

info() {
  printf '  %s\n' "$*"
}

warn() {
  printf '\033[1;33mATTENTION: %s\033[0m\n' "$*" >&2
}

fail() {
  printf '\n\033[1;31mÉCHEC: %s\033[0m\n' "$*" >&2
  exit 1
}

cleanup() {
  if [[ -n "$TEMP_DIR" && -d "$TEMP_DIR" ]]; then
    rm -rf -- "$TEMP_DIR"
  fi
}
trap cleanup EXIT

usage() {
  cat <<'USAGE'
Usage: scripts/prepare-release.sh [--require-clean] [--help]

Prépare localement une release Nemo en reproduisant les contrôles CI connus,
les tests des installateurs, la compilation release et un essai de packaging.

Le script :
  1. vérifie les outils, le workspace, les versions et les fichiers de release,
     puis le contenu de la release (scripts/check-release-content.py) : notes
     docs/releases/v<version>.md publiées telles quelles, entrée du changelog,
     mentions de version, liens de la documentation ; et que le tag v<version>
     est encore libre en local et sur origin ;
  2. applique cargo fmt --all ;
  3. vérifie la syntaxe des scripts Shell et PowerShell (si pwsh est disponible) ;
  4. exécute les tests des installateurs et désinstallateurs Unix ;
  5. exécute ./scripts/verify.sh all (contrats, format, Clippy, tests,
     documentation Rust, licences et diff Git) ;
  6. construit le binaire release avec --locked et vérifie les commandes CLI ;
  7. répète localement la structure de packaging Unix du workflow de release.

Options :
  --require-clean  échoue si le dépôt contient des changements suivis ou non
                   suivis après le formatage et les vérifications.
  -h, --help       affiche cette aide.

Ce script ne crée ni commit, ni tag, ni GitHub Release et ne publie aucun binaire.
Les builds macOS/Windows et les tests PowerShell natifs restent validés par la CI
sur leurs runners respectifs.
USAGE
}

while (($#)); do
  case "$1" in
    --require-clean)
      REQUIRE_CLEAN=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "option inconnue : $1 (utilise --help)"
      ;;
  esac
  shift
done

cd "$ROOT_DIR"

case "$(uname -s)" in
  Linux|Darwin) ;;
  *)
    fail "plateforme locale non prise en charge : $(uname -s). Utilise Linux/macOS ; Windows est contrôlé par le runner Windows de GitHub Actions."
    ;;
esac

section "Préflight de l'environnement"
for tool in git cargo rustc rustfmt python3 bash sh tar grep sed awk mktemp; do
  command -v "$tool" >/dev/null 2>&1 || fail "outil requis absent : $tool"
done

[[ -f Cargo.toml && -f Cargo.lock ]] || fail "Cargo.toml ou Cargo.lock absent à la racine du dépôt"
[[ -f .github/workflows/ci.yml ]] || fail "workflow CI introuvable"
[[ -f .github/workflows/release.yml ]] || fail "workflow de release introuvable"
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail "le dépôt Git est introuvable"
git rev-parse --verify HEAD >/dev/null 2>&1 || fail "aucun commit HEAD : crée au moins un commit avant la préparation de release"

cargo clippy --version >/dev/null 2>&1 || fail "Clippy absent ; exécute : rustup component add clippy"
rustfmt --version >/dev/null 2>&1 || fail "rustfmt absent ; exécute : rustup component add rustfmt"
command -v cargo-deny >/dev/null 2>&1 || fail "cargo-deny absent ; installe la même version que la CI : cargo install cargo-deny --locked --version 0.22.0"

DENY_VERSION="$(cargo-deny --version 2>&1 || true)"
[[ "$DENY_VERSION" == *"0.22.0"* ]] || fail "la CI utilise cargo-deny 0.22.0, version locale détectée : ${DENY_VERSION:-inconnue}"

RUST_VERSION="$(rustc --version)"
CARGO_VERSION="$(cargo --version)"
info "$RUST_VERSION"
info "$CARGO_VERSION"
info "$(rustfmt --version)"
info "$DENY_VERSION"

section "Cohérence des versions et métadonnées release"
METADATA_FILE="$(mktemp)"
trap 'rm -f -- "$METADATA_FILE"; cleanup' EXIT
cargo metadata --locked --no-deps --format-version 1 > "$METADATA_FILE" \
  || fail "cargo metadata --locked a échoué"

VERSION="$(python3 - "$METADATA_FILE" <<'PY'
from __future__ import annotations

import json
import pathlib
import sys

metadata_path = pathlib.Path(sys.argv[1])
metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
packages = metadata.get("packages", [])
if not packages:
    raise SystemExit("[release] cargo metadata ne retourne aucune crate du workspace")

expected = packages[0].get("version")
if not isinstance(expected, str) or not expected:
    raise SystemExit("[release] version des packages Cargo absente")

mismatches = [
    f"{package.get('name')}: {package.get('version')}"
    for package in packages
    if package.get("version") != expected
]
if mismatches:
    raise SystemExit(
        "[release] versions de crates incohérentes avec le workspace "
        f"({expected}) : " + ", ".join(mismatches)
    )
print(expected)
PY
)" || fail "versions du workspace incohérentes"

[[ -f "docs/releases/v${VERSION}.md" ]] \
  || fail "notes de release manquantes : docs/releases/v${VERSION}.md"
grep -Eq "^## \\[${VERSION//./\\.}\\]" CHANGELOG.md \
  || fail "entrée [${VERSION}] absente de CHANGELOG.md"

RELEASE_WORKFLOW=.github/workflows/release.yml
for required_file in \
  LICENSE \
  assets/fonts/inter/LICENSE.txt \
  assets/fonts/dejavu/LICENSE \
  config/defaults.json \
  scripts/install.sh \
  scripts/install.ps1; do
  [[ -f "$required_file" ]] || fail "fichier nécessaire au packaging absent : $required_file"
  grep -Fq "$required_file" "$RELEASE_WORKFLOW" \
    || fail "$required_file existe mais n'est pas référencé par le workflow de release"
done

grep -Fq 'cargo build --release --locked -p nemo-cli --bin nemo' "$RELEASE_WORKFLOW" \
  || fail "la commande de build du workflow de release a changé ; revois le script de préflight"
grep -Fq 'sha256sum nemo-* install.sh install.ps1 > SHA256SUMS.txt' "$RELEASE_WORKFLOW" \
  || fail "la génération des sommes SHA-256 (archives et installateurs) est absente du workflow de release"
grep -Fq 'gh release upload' "$RELEASE_WORKFLOW" \
  || fail "la publication des assets est absente du workflow de release"
grep -Fq 'cp LICENSE package/nemo/LICENSE' "$RELEASE_WORKFLOW" \
  || fail "la licence n'est pas incluse dans le paquet Unix"
grep -Fq 'Copy-Item LICENSE package/nemo/LICENSE' "$RELEASE_WORKFLOW" \
  || fail "la licence n'est pas incluse dans le paquet Windows"

for runner in ubuntu-24.04 macos-15 macos-15-intel windows-2022; do
  grep -Fq "$runner" "$RELEASE_WORKFLOW" \
    || fail "runner de release absent de la matrice : $runner"
done
if command -v actionlint >/dev/null 2>&1; then
  actionlint .github/workflows/*.yml || fail "actionlint a détecté une erreur dans les workflows GitHub Actions"
else
  warn "actionlint absent : validation statique avancée des workflows ignorée (ce contrôle n'est pas actuellement exécuté par la CI)"
fi
grep -Fq 'tags: ["v*"]' "$RELEASE_WORKFLOW" \
  || fail "le workflow de release ne se déclenche plus sur les tags v*"
grep -Fq 'docs/releases/${GITHUB_REF_NAME}.md' "$RELEASE_WORKFLOW" \
  || fail "le workflow de release ne prend plus son texte dans docs/releases/<tag>.md"
grep -Fq -- '--draft --verify-tag' "$RELEASE_WORKFLOW" \
  || fail "le workflow de release ne crée plus la release en brouillon"
grep -Fq -- '--draft=false' "$RELEASE_WORKFLOW" \
  || fail "le workflow de release ne publie plus le brouillon en dernier"
grep -Fq "if: github.ref_type == 'tag'" "$RELEASE_WORKFLOW" \
  || fail "la publication n'est plus réservée aux tags"
grep -Fq 'scripts/check-release-content.py' "$RELEASE_WORKFLOW" \
  || fail "le workflow de release ne contrôle plus le contenu de la release au tag"
info "Version workspace : ${VERSION}"
info "Workflow de release : tag v*, build locked, archives, SHA-256, brouillon publié en dernier, quatre runners"

section "Contenu de la release v${VERSION}"
python3 scripts/check-release-content.py "$VERSION" \
  || fail "contenu de la release incomplet (voir ci-dessus)"

# Le tag se crée après ce préflight : il doit être encore libre, en local comme
# sur le dépôt distant (une version publiée ne se republie pas).
TAG="v${VERSION}"
if git rev-parse -q --verify "refs/tags/${TAG}" >/dev/null; then
  fail "le tag ${TAG} existe déjà en local ; une version publiée ne se republie pas (scripts/bump-version.sh)"
fi
if REMOTE_TAGS="$(GIT_TERMINAL_PROMPT=0 timeout 20 git ls-remote --tags origin "refs/tags/${TAG}" 2>/dev/null)"; then
  [[ -z "$REMOTE_TAGS" ]] \
    || fail "le tag ${TAG} existe déjà sur origin ; une version publiée ne se republie pas (scripts/bump-version.sh)"
  info "Tag ${TAG} libre en local et sur origin"
else
  warn "dépôt distant injoignable : impossible de vérifier que ${TAG} n'existe pas sur origin"
fi
BRANCH="$(git branch --show-current)"
case "$BRANCH" in
  develop|main) info "Branche : ${BRANCH}" ;;
  *) warn "branche « ${BRANCH:-détachée} » : une release passe par develop, une PR vers main, puis un tag sur main" ;;
esac

section "Formatage Rust"
cargo fmt --all

section "Syntaxe des scripts Unix"
bash -n scripts/*.sh
info "Tous les scripts Bash sont syntaxiquement valides"

section "Syntaxe PowerShell"
if command -v pwsh >/dev/null 2>&1; then
  NEMO_REPO_ROOT="$ROOT_DIR" pwsh -NoLogo -NoProfile -NonInteractive -Command '
    $ErrorActionPreference = "Stop"
    $root = $env:NEMO_REPO_ROOT
    $files = @(
      "scripts/install.ps1",
      "scripts/uninstall.ps1",
      "scripts/test-uninstall.ps1",
      "scripts/start-from-source.ps1"
    )
    foreach ($file in $files) {
      $path = Join-Path $root $file
      if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Fichier PowerShell introuvable : $file"
      }
      [void][scriptblock]::Create((Get-Content -LiteralPath $path -Raw))
      Write-Output "Syntaxe OK : $file"
    }
  ' || fail "analyse syntaxique PowerShell échouée"
else
  warn "pwsh absent : analyse PowerShell ignorée localement ; le job Windows de la CI doit valider les scripts et test-uninstall.ps1"
fi

section "Tests des installateurs et désinstallateurs Unix"
bash scripts/test-release-installers.sh
bash scripts/test-uninstall.sh

section "Suite complète de vérification Nemo (contrats, qualité, tests, docs, licences)"
./scripts/verify.sh all

section "Build release verrouillé"
cargo build --release --locked -p nemo-cli --bin nemo

TARGET_DIR="$(python3 - "$METADATA_FILE" <<'PY'
import json
import pathlib
import sys
metadata = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
print(metadata["target_directory"])
PY
)"
NEMO_BIN="$TARGET_DIR/release/nemo"
[[ -x "$NEMO_BIN" ]] || fail "binaire release absent ou non exécutable : $NEMO_BIN"

VERSION_OUTPUT="$("$NEMO_BIN" --version 2>&1)" \
  || fail "nemo --version a échoué"
[[ "$VERSION_OUTPUT" == *"${VERSION}"* ]] \
  || fail "version du binaire inattendue : ${VERSION_OUTPUT} (attendu ${VERSION})"
"$NEMO_BIN" --help >/dev/null || fail "nemo --help a échoué"
"$NEMO_BIN" deps --help >/dev/null || fail "nemo deps --help a échoué"
"$NEMO_BIN" doctor --help >/dev/null || fail "nemo doctor --help a échoué"
"$NEMO_BIN" config asr --help >/dev/null || fail "nemo config asr --help a échoué"
"$NEMO_BIN" config asr engine --help >/dev/null || fail "nemo config asr engine --help a échoué"
"$NEMO_BIN" deps asr-models --help >/dev/null || fail "nemo deps asr-models --help a échoué"
"$NEMO_BIN" config asr local transcribe-set --help >/dev/null || fail "nemo config asr local transcribe-set --help a échoué"
"$NEMO_BIN" discover --json --command config.asr >/dev/null || fail "nemo discover config.asr a échoué"
info "$VERSION_OUTPUT"
info "Aides CLI principales exécutées avec succès"

section "Répétition locale du packaging Unix"
case "$(uname -s):$(uname -m)" in
  Linux:x86_64|Darwin:x86_64|Darwin:arm64|Darwin:aarch64) ;;
  *) fail "cible Unix locale non présente dans la matrice de release : $(uname -s) $(uname -m)" ;;
esac

TEMP_DIR="$(mktemp -d)"
PACKAGE_DIR="$TEMP_DIR/package/nemo"
mkdir -p "$PACKAGE_DIR/config"
cp "$NEMO_BIN" "$PACKAGE_DIR/nemo"
cp LICENSE "$PACKAGE_DIR/LICENSE"
# Licences des polices intégrées au binaire (export PDF).
mkdir -p "$PACKAGE_DIR/licenses/fonts"
cp assets/fonts/inter/LICENSE.txt "$PACKAGE_DIR/licenses/fonts/Inter-LICENSE.txt"
cp assets/fonts/dejavu/LICENSE "$PACKAGE_DIR/licenses/fonts/DejaVu-LICENSE.txt"
cp config/defaults.json "$PACKAGE_DIR/config/defaults.json"

LOCAL_ARCHIVE="$TEMP_DIR/nemo-preflight-${VERSION}.tar.gz"
tar -czf "$LOCAL_ARCHIVE" -C "$TEMP_DIR/package" nemo
ARCHIVE_LIST="$TEMP_DIR/archive-list.txt"
tar -tzf "$LOCAL_ARCHIVE" > "$ARCHIVE_LIST" \
  || fail "archive de packaging locale illisible"
for expected in \
  nemo/nemo \
  nemo/LICENSE \
  nemo/licenses/fonts/Inter-LICENSE.txt \
  nemo/licenses/fonts/DejaVu-LICENSE.txt \
  nemo/config/defaults.json; do
  grep -Fxq "$expected" "$ARCHIVE_LIST" \
    || fail "fichier absent de l'archive de préflight : $expected"
done
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "$LOCAL_ARCHIVE" > "$LOCAL_ARCHIVE.sha256"
elif command -v shasum >/dev/null 2>&1; then
  shasum -a 256 "$LOCAL_ARCHIVE" > "$LOCAL_ARCHIVE.sha256"
else
  fail "sha256sum/shasum absent : impossible de vérifier l'archive locale"
fi
info "Structure Unix de packaging conforme au workflow"
info "Archive temporaire et somme SHA-256 générées avec succès"

section "Contrôle final Git"
git diff --check HEAD || fail "git diff --check HEAD a échoué"

if [[ "$REQUIRE_CLEAN" == true ]]; then
  if [[ -n "$(git status --porcelain --untracked-files=all)" ]]; then
    git status --short
    fail "le dépôt n'est pas propre (--require-clean demandé). Vérifie/committe les modifications de formatage ou les autres changements."
  fi
else
  if [[ -n "$(git status --porcelain --untracked-files=all)" ]]; then
    info "Le dépôt contient des changements (aucun commit/tag n'a été créé) :"
    git status --short
  else
    info "Dépôt propre"
  fi
fi

ELAPSED="$(( $(date +%s) - STARTED_AT ))"
printf '\n\033[1;32mPRÉPARATION TERMINÉE : Nemo v%s — %ss\033[0m\n' "$VERSION" "$ELAPSED"
printf '%s\n' \
  "Les contrôles locaux et le build release ont réussi." \
  "La CI native macOS/Windows reste à valider sur GitHub Actions avant de publier." \
  "Aucun commit, tag ou GitHub Release n'a été créé." \
  "Ensuite : PR develop → main (CI et répétition de release vertes), puis depuis main :" \
  "  git tag ${TAG} && git push origin ${TAG}"
