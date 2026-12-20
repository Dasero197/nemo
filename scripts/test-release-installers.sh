#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

# Nemo installe lui-même ses dépendances : aucun script de dépendance n'est
# livré, et `nemo update` vérifie l'installateur publié avec la release.
if grep -Eq 'install-whisper|download-whisper-model|install-github-release-binary|package/nemo/scripts' \
  "$ROOT_DIR/.github/workflows/release.yml"; then
  fail "le packaging release livre encore des scripts de dépendance"
fi
grep -Fq 'sha256sum nemo-* install.sh install.ps1 > SHA256SUMS.txt' "$ROOT_DIR/.github/workflows/release.yml" \
  || fail "les installateurs ne sont pas publiés avec leurs sommes SHA-256"

grep -Fq 'cp LICENSE package/nemo/LICENSE' "$ROOT_DIR/.github/workflows/release.yml" \
  || fail "la licence AGPL n'est pas incluse dans le paquet Unix"
grep -Fq 'Copy-Item LICENSE package/nemo/LICENSE' "$ROOT_DIR/.github/workflows/release.yml" \
  || fail "la licence AGPL n'est pas incluse dans le paquet Windows"

grep -Fq -- '--progress-bar' "$ROOT_DIR/scripts/install.sh" \
  || fail "l'installateur Unix n'affiche pas la progression du téléchargement"
grep -Fq 'Write-Progress -Activity $Activity' "$ROOT_DIR/scripts/install.ps1" \
  || fail "l'installateur Windows n'affiche pas la progression du téléchargement"

# An explicit install of the already-installed version must exit before
# downloading a release archive or checksums.
WORKSPACE_VERSION="$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' "$ROOT_DIR/Cargo.toml")"
UPDATE_HOME="$TEMP_DIR/update-home"
UPDATE_FAKE_BIN="$TEMP_DIR/update-fake-bin"
mkdir -p "$UPDATE_HOME/.local/bin" "$UPDATE_FAKE_BIN"
cat > "$UPDATE_HOME/.local/bin/nemo" <<'NEMO_VERSION_STUB'
#!/bin/sh
[ "${1:-}" = "--version" ] || exit 2
printf 'nemo %s\n' "$NEMO_TEST_VERSION"
NEMO_VERSION_STUB
chmod +x "$UPDATE_HOME/.local/bin/nemo"
cat > "$UPDATE_FAKE_BIN/curl" <<'CURL_MUST_NOT_RUN'
#!/bin/sh
set -eu
url=''
for argument in "$@"; do url="$argument"; done
case "$url" in
  *api.github.com/repos/Dasero197/nemo/releases/latest)
    printf 'api-query\n' >> "$NEMO_TEST_API_MARKER"
    printf '{"tag_name":"v%s"}\n' "$NEMO_TEST_VERSION"
    ;;
  *)
    printf 'unexpected release-asset download\n' >> "$NEMO_TEST_ASSET_MARKER"
    exit 99
    ;;
esac
CURL_MUST_NOT_RUN
chmod +x "$UPDATE_FAKE_BIN/curl"
(
  export HOME="$UPDATE_HOME"
  export PATH="$UPDATE_FAKE_BIN:$PATH"
  export NEMO_TEST_VERSION="$WORKSPACE_VERSION"
  export NEMO_TEST_API_MARKER="$TEMP_DIR/update-api-query.txt"
  export NEMO_TEST_ASSET_MARKER="$TEMP_DIR/unexpected-release-download.txt"
  bash "$ROOT_DIR/scripts/install.sh" --version "v$WORKSPACE_VERSION" \
    > "$TEMP_DIR/already-current.txt"
  grep -Fq "Nemo $WORKSPACE_VERSION est déjà installé" "$TEMP_DIR/already-current.txt" \
    || fail "l'installateur n'a pas annoncé la version déjà présente"
  [[ ! -e "$NEMO_TEST_API_MARKER" && ! -e "$NEMO_TEST_ASSET_MARKER" ]] \
    || fail "l'installateur a contacté le réseau pour une version explicitement déjà installée"
  bash "$ROOT_DIR/scripts/install.sh" > "$TEMP_DIR/already-latest.txt"
  grep -Fq "Nemo $WORKSPACE_VERSION est déjà installé" "$TEMP_DIR/already-latest.txt" \
    || fail "l'installateur n'a pas reconnu la version installée de la dernière release"
  grep -Fq 'api-query' "$NEMO_TEST_API_MARKER" \
    || fail "l'installateur n'a pas vérifié le tag de la dernière release"
  [[ ! -e "$NEMO_TEST_ASSET_MARKER" ]] \
    || fail "l'installateur a téléchargé l'archive Nemo déjà installée"
)

# Exercise the Linux shared-library preflight with a deterministic ldd stub.
RUNTIME_CHECK_FUNCTION="$TEMP_DIR/runtime-check-function.sh"
sed -n '/^check_linux_runtime_libraries() {$/,/^}$/p' "$ROOT_DIR/scripts/install.sh" > "$RUNTIME_CHECK_FUNCTION"
[[ -s "$RUNTIME_CHECK_FUNCTION" ]] || fail "check_linux_runtime_libraries introuvable dans scripts/install.sh"
RUNTIME_FAKE_BIN="$TEMP_DIR/runtime-fake-bin"
mkdir -p "$RUNTIME_FAKE_BIN"
cat > "$RUNTIME_FAKE_BIN/ldd" <<'LDD_OK'
#!/bin/sh
printf '%s\n' 'libc.so.6 => /lib/libc.so.6 (0x0000)' 'libasound.so.2 => /lib/libasound.so.2 (0x0000)'
LDD_OK
chmod +x "$RUNTIME_FAKE_BIN/ldd"
(
  export PATH="$RUNTIME_FAKE_BIN:$PATH"
  # shellcheck source=/dev/null
  source "$RUNTIME_CHECK_FUNCTION"
  check_linux_runtime_libraries "$TEMP_DIR/nemo"
)
cat > "$RUNTIME_FAKE_BIN/ldd" <<'LDD_MISSING'
#!/bin/sh
printf '%s\n' 'libasound.so.2 => not found' 'libexemple.so.7 => not found'
LDD_MISSING
chmod +x "$RUNTIME_FAKE_BIN/ldd"
if (
  export PATH="$RUNTIME_FAKE_BIN:$PATH"
  # shellcheck source=/dev/null
  source "$RUNTIME_CHECK_FUNCTION"
  check_linux_runtime_libraries "$TEMP_DIR/nemo" 2>"$TEMP_DIR/runtime-error.txt"
); then
  fail "le précontrôle runtime a accepté des bibliothèques manquantes"
fi
grep -Fq 'libasound.so.2' "$TEMP_DIR/runtime-error.txt" || fail "le précontrôle n'a pas indiqué libasound.so.2"
grep -Fq 'libexemple.so.7' "$TEMP_DIR/runtime-error.txt" || fail "le précontrôle n'a pas indiqué toutes les bibliothèques manquantes"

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
