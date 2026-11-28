#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

# Exercise the actual append_path_block function from the streamed installer.
FUNCTION_FILE="$TEMP_DIR/append-path-function.sh"
sed -n '/^append_path_block() {$/,/^}$/p' "$ROOT_DIR/scripts/install.sh" > "$FUNCTION_FILE"
[[ -s "$FUNCTION_FILE" ]] || fail "append_path_block introuvable dans scripts/install.sh"

HOME_TEST="$TEMP_DIR/home"
mkdir -p "$HOME_TEST"
(
  export HOME="$HOME_TEST"
  export PATH="/usr/bin:/bin"
  # shellcheck source=/dev/null
  source "$FUNCTION_FILE"

  append_path_block "$HOME/.profile"
  bash -n "$HOME/.profile"
  grep -Fq '# Added by Nemo installer: user-local command directory.' "$HOME/.profile"
  bash -c 'source "$1"; case ":$PATH:" in *":$HOME/.local/bin:"*) exit 0 ;; *) exit 1 ;; esac' \
    bash "$HOME/.profile"

  # Repeated installation must not duplicate the managed block.
  append_path_block "$HOME/.profile"
  [[ "$(grep -Fc '# Added by Nemo installer: user-local command directory.' "$HOME/.profile")" == 1 ]]

  # Existing startup files keep their contents and permissions.
  printf '# user configuration' > "$HOME/.bashrc"
  chmod 0600 "$HOME/.bashrc"
  append_path_block "$HOME/.bashrc"
  bash -n "$HOME/.bashrc"
  if stat -c '%a' "$HOME/.bashrc" >/dev/null 2>&1; then
    file_mode="$(stat -c '%a' "$HOME/.bashrc")"
  else
    file_mode="$(stat -f '%Lp' "$HOME/.bashrc")"
  fi
  [[ "$file_mode" == 600 ]]
  grep -Fq '# user configuration' "$HOME/.bashrc"
  [[ "$(grep -Fc '# Added by Nemo installer: user-local command directory.' "$HOME/.bashrc")" == 1 ]]
)

# Verify that review archives retain PowerShell source files. The production
# archive script derives its file list from Git, so use an isolated test repo.
ARCHIVE_REPO="$TEMP_DIR/archive-repo"
DOWNLOADS="$TEMP_DIR/downloads"
mkdir -p "$ARCHIVE_REPO/scripts" "$DOWNLOADS"
cp "$ROOT_DIR/scripts/archive-code-docs.sh" "$ARCHIVE_REPO/scripts/archive-code-docs.sh"
printf '%s\n' 'Write-Output "installer"' > "$ARCHIVE_REPO/scripts/install.ps1"
printf '%s\n' 'function Test-Nemo {}' > "$ARCHIVE_REPO/scripts/Nemo.psm1"
printf '%s\n' 'ModuleVersion = "1.0"' > "$ARCHIVE_REPO/scripts/Nemo.psd1"
(
  cd "$ARCHIVE_REPO"
  git init -q
  git add scripts
  XDG_DOWNLOAD_DIR="$DOWNLOADS" bash scripts/archive-code-docs.sh >/dev/null
)
ARCHIVE="$(find "$DOWNLOADS" -maxdepth 1 -type f -name 'nemo-code-docs_*.tar.gz' -print | head -n 1)"
[[ -n "$ARCHIVE" ]] || fail "archive de revue non générée"

# Read the complete listing before searching it. Piping tar directly to
# `grep -q` can make grep close the pipe early; with `pipefail`, tar then
# reports a broken stdout pipe and a present file is incorrectly reported
# as missing (this is reproducible on some Ubuntu runner timings).
ARCHIVE_CONTENTS="$TEMP_DIR/archive-contents.txt"
tar -tzf "$ARCHIVE" > "$ARCHIVE_CONTENTS" \
  || fail "impossible de lire le contenu de l'archive de revue"
for expected in scripts/install.ps1 scripts/Nemo.psm1 scripts/Nemo.psd1; do
  grep -Fxq "$expected" "$ARCHIVE_CONTENTS" \
    || fail "fichier PowerShell absent de l'archive : $expected"
done

printf 'Installateurs et archive de revue : vérifications réussies.\n'
