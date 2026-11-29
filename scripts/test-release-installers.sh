#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

for support_script in \
  scripts/install-whisper.cpp.sh \
  scripts/download-whisper-model.sh \
  scripts/install-whisper.ps1 \
  scripts/download-whisper-model.ps1; do
  grep -Fq "$support_script" "$ROOT_DIR/.github/workflows/release.yml" \
    || fail "script de dépendance absent du packaging release : $support_script"
done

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


# Exercise the actual POSIX model downloader with a local curl stub: validate
# the checksum path, custom destination and refusal to publish corrupt bytes.
MODEL_FIXTURE="$TEMP_DIR/model-fixture.bin"
FAKE_BIN="$TEMP_DIR/fake-bin"
mkdir -p "$FAKE_BIN"
dd if=/dev/zero of="$MODEL_FIXTURE" bs=1024 count=1024 2>/dev/null
if command -v sha256sum >/dev/null 2>&1; then
  MODEL_SHA256="$(sha256sum "$MODEL_FIXTURE" | awk '{print tolower($1)}')"
else
  MODEL_SHA256="$(shasum -a 256 "$MODEL_FIXTURE" | awk '{print tolower($1)}')"
fi
cat > "$FAKE_BIN/curl" <<'CURL_STUB'
#!/bin/sh
set -eu
output=''
while [ "$#" -gt 0 ]; do
  case "$1" in
    --output)
      output="$2"
      shift 2
      ;;
    *) shift ;;
  esac
done
[ -n "$output" ] || { printf 'missing --output\n' >&2; exit 2; }
cp "$NEMO_TEST_MODEL_FIXTURE" "$output"
CURL_STUB
chmod +x "$FAKE_BIN/curl"
MODEL_DESTINATION="$TEMP_DIR/custom-models/whisper-small.bin"
(
  export HOME="$TEMP_DIR/model-home"
  export XDG_CACHE_HOME="$TEMP_DIR/model-cache"
  export PATH="$FAKE_BIN:$PATH"
  export NEMO_TEST_MODEL_FIXTURE="$MODEL_FIXTURE"
  export NEMO_WHISPER_MODEL_FILENAME='whisper-small.bin'
  export NEMO_WHISPER_MODEL_REPOSITORY='test-owner/test-models'
  export NEMO_WHISPER_MODEL_REVISION='0123456789abcdef0123456789abcdef01234567'
  export NEMO_WHISPER_MODEL_SHA256="$MODEL_SHA256"
  export NEMO_WHISPER_MODEL_PATH="$MODEL_DESTINATION"
  sh "$ROOT_DIR/scripts/download-whisper-model.sh" small >/dev/null
  [ -f "$MODEL_DESTINATION" ] || fail "le modèle n'a pas été installé dans le chemin personnalisé"
  if sh "$ROOT_DIR/scripts/download-whisper-model.sh" small >/dev/null 2>&1; then
    fail "le téléchargeur a écrasé un modèle existant"
  fi
  export NEMO_WHISPER_MODEL_PATH="$TEMP_DIR/corrupt-model.bin"
  export NEMO_WHISPER_MODEL_SHA256='0000000000000000000000000000000000000000000000000000000000000000'
  if sh "$ROOT_DIR/scripts/download-whisper-model.sh" small >/dev/null 2>&1; then
    fail "le téléchargeur a accepté un modèle avec un SHA-256 incorrect"
  fi
  [ ! -e "$NEMO_WHISPER_MODEL_PATH" ] || fail "un modèle au SHA-256 incorrect a été publié"
)

printf 'Installateurs et archive de revue : vérifications réussies.\n'
