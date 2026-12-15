#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

HOME_TEST="$TEMP_DIR/home"
CONFIG_HOME="$HOME_TEST/.config"
DATA_HOME="$HOME_TEST/.local/share"
CACHE_HOME="$HOME_TEST/.cache"
INSTALL_BIN="$HOME_TEST/.local/bin"
OS="$(uname -s)"
case "$OS" in
  Linux)
    CONFIG_DIR="$CONFIG_HOME/nemo"
    DATA_DIR="$DATA_HOME/nemo"
    CACHE_DIR="$CACHE_HOME/nemo"
    WHISPER_CACHE_DIR="$CACHE_DIR"
    SHARED_CONFIG_DATA=false
    ;;
  Darwin)
    PROJECT_DIR="$HOME_TEST/Library/Application Support/org.Nemo.Nemo"
    CONFIG_DIR="$PROJECT_DIR"
    DATA_DIR="$PROJECT_DIR"
    CACHE_DIR="$HOME_TEST/Library/Caches/org.Nemo.Nemo"
    WHISPER_CACHE_DIR="$CACHE_HOME/nemo"
    SHARED_CONFIG_DATA=true
    ;;
  *)
    fail "plateforme de test non prise en charge : $OS"
    ;;
esac

mkdir -p \
  "$CONFIG_DIR/pdf/themes/custom" \
  "$DATA_DIR/logs" \
  "$DATA_DIR/resources/typst/0.15.1" \
  "$DATA_DIR/runtime/asr/faster-whisper/current" \
  "$DATA_DIR/dependency-scripts" \
  "$DATA_DIR/vault" \
  "$CACHE_DIR/src/whisper.cpp-test" \
  "$WHISPER_CACHE_DIR/src/whisper.cpp-legacy-test" \
  "$INSTALL_BIN" \
  "$HOME_TEST/.config/fish/conf.d"

printf '%s\n' 'providers = []' > "$CONFIG_DIR/providers.toml"
printf '%s\n' 'timezone = "UTC"' > "$CONFIG_DIR/defaults.toml"
printf '%s\n' '{}' > "$CONFIG_DIR/pdf/themes/custom/theme.json"
printf '%s\n' '{}' > "$DATA_DIR/defaults.json"
printf '%s\n' 'log' > "$DATA_DIR/logs/nemo-test.log"
printf '%s\n' 'vault data must survive' > "$DATA_DIR/vault/keep.txt"
printf '%s\n' 'whisper source' > "$CACHE_DIR/src/whisper.cpp-test/README.md"
printf '%s\n' 'legacy whisper source' > "$WHISPER_CACHE_DIR/src/whisper.cpp-legacy-test/README.md"
printf '%s\n' '# user profile content' > "$HOME_TEST/.profile"
cat >> "$HOME_TEST/.profile" <<'PROFILE'

# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
PROFILE
printf '%s\n' '# custom bash config' > "$HOME_TEST/.bashrc"
cat >> "$HOME_TEST/.bashrc" <<'PROFILE'

# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
PROFILE
printf '%s\n' 'fish_add_path "$HOME/.local/bin"' > "$HOME_TEST/.config/fish/conf.d/nemo-path.fish"

# A stub binary accepts the keyring-purge command, allowing a deterministic test
# without accessing the developer's actual OS credential store.
cat > "$INSTALL_BIN/nemo" <<'STUB'
#!/usr/bin/env bash
[[ "$*" == "config providers remove-all-credentials" ]]
STUB
chmod +x "$INSTALL_BIN/nemo"
printf '%s\n' 'whisper binary' > "$INSTALL_BIN/whisper-cli"

run_uninstaller() {
  if [[ "$OS" == Darwin ]]; then
    # Disposition macOS par défaut (Library/…) : sans XDG_*, que Nemo et le
    # désinstalleur honorent aussi sur macOS quand elles sont définies.
    env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME \
      HOME="$HOME_TEST" \
      bash "$ROOT_DIR/scripts/uninstall.sh" "$@"
  else
    env \
      HOME="$HOME_TEST" \
      XDG_CONFIG_HOME="$CONFIG_HOME" \
      XDG_DATA_HOME="$DATA_HOME" \
      XDG_CACHE_HOME="$CACHE_HOME" \
      bash "$ROOT_DIR/scripts/uninstall.sh" "$@"
  fi
}

run_uninstaller --dry-run >/dev/null
[[ -f "$INSTALL_BIN/nemo" ]] || fail "--dry-run a supprimé le binaire"
[[ -f "$DATA_DIR/vault/keep.txt" ]] || fail "--dry-run a touché au vault"

run_uninstaller --yes >/dev/null

for removed in \
  "$INSTALL_BIN/nemo" \
  "$INSTALL_BIN/whisper-cli" \
  "$DATA_DIR/defaults.json" \
  "$DATA_DIR/logs" \
  "$DATA_DIR/resources" \
  "$DATA_DIR/runtime" \
  "$DATA_DIR/dependency-scripts" \
  "$CACHE_DIR" \
  "$WHISPER_CACHE_DIR" \
  "$HOME_TEST/.config/fish/conf.d/nemo-path.fish"; do
  [[ ! -e "$removed" ]] || fail "résidu Nemo après désinstallation : $removed"
done

if [[ "$SHARED_CONFIG_DATA" == false ]]; then
  [[ ! -e "$CONFIG_DIR" ]] || fail "le dossier de configuration Linux subsiste"
else
  for removed in "$CONFIG_DIR/providers.toml" "$CONFIG_DIR/defaults.toml" "$CONFIG_DIR/pdf/themes"; do
    [[ ! -e "$removed" ]] || fail "résidu de configuration macOS : $removed"
  done
fi

[[ -f "$DATA_DIR/vault/keep.txt" ]] || fail "le vault par défaut a été supprimé"
[[ ! -e "$HOME_TEST/.config/fish/conf.d" ]] || fail "le dossier Fish Nemo vide subsiste"
grep -Fq '# user profile content' "$HOME_TEST/.profile" || fail "contenu utilisateur de .profile perdu"
grep -Fq '# custom bash config' "$HOME_TEST/.bashrc" || fail "contenu utilisateur de .bashrc perdu"
if grep -Fq '# Added by Nemo installer:' "$HOME_TEST/.profile" "$HOME_TEST/.bashrc"; then
  fail "un bloc PATH Nemo subsiste dans les profils shell"
fi
bash -n "$HOME_TEST/.profile" "$HOME_TEST/.bashrc"

printf 'Désinstallation %s : tests réussis (vault préservé, résidus gérés supprimés).\n' "$OS"
