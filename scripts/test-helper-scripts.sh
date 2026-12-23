#!/usr/bin/env bash
# Tests hermétiques des scripts d'aide : aucun réseau, aucun HOME réel, aucune
# commande Nemo hors d'un environnement jetable. Le binaire Nemo est celui de
# NEMO_BIN, ou target/debug/nemo ; les contrôles qui en ont besoin sont ignorés
# (avec un message) s'il n'existe pas.
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT
fail() { printf 'ECHEC: %s\n' "$*" >&2; exit 1; }

# --- git-finish-patch.sh : le filtre de chemins sensibles --------------------
FILTER="$TEMP_DIR/filter.sh"
sed -n '/^is_protected_path() {/,/^}/p' "$ROOT_DIR/scripts/git-finish-patch.sh" > "$FILTER"
[[ -s "$FILTER" ]] || fail "is_protected_path introuvable"
# shellcheck disable=SC1090
source "$FILTER"
while IFS= read -r tracked; do
  if is_protected_path "$tracked"; then fail "fichier versionné refusé à tort : $tracked"; fi
done < <(git -C "$ROOT_DIR" ls-files)
for sensitive in secrets.toml config/secrets.json secrets.env secrets.sh scripts/secrets.py secrets.ps1 docs/secrets.md credentials.json id_rsa; do
  is_protected_path "$sensitive" || fail "chemin sensible non protégé : $sensitive"
done

# --- bootstrap-check.sh : le message ne doit rien exécuter -------------------
TREE="$TEMP_DIR/tree"
mkdir -p "$TREE/scripts" "$TREE/bin"
cp "$ROOT_DIR/scripts/bootstrap-check.sh" "$TREE/scripts/"
for tool in git rustc rustfmt; do
  printf '#!/usr/bin/env bash\necho "%s 0"\n' "$tool" > "$TREE/bin/$tool"
done
printf '#!/usr/bin/env bash\necho "cargo $*" >> "%s/cargo.log"\necho "cargo 0"\n' "$TEMP_DIR" > "$TREE/bin/cargo"
chmod 0755 "$TREE"/bin/*
PATH="$TREE/bin:$PATH" bash "$TREE/scripts/bootstrap-check.sh" > "$TEMP_DIR/bootstrap.out" 2> "$TEMP_DIR/bootstrap.err"
if grep -q generate-lockfile "$TEMP_DIR/cargo.log" 2>/dev/null; then fail "bootstrap-check exécute cargo generate-lockfile"; fi
grep -Fq '`cargo generate-lockfile`' "$TEMP_DIR/bootstrap.err" || fail "message Cargo.lock absent ou altéré"

# --- find-whisper.sh : suggestions de commandes valides ----------------------
FAKE_HOME="$TEMP_DIR/home"
mkdir -p "$FAKE_HOME/.local/bin" "$FAKE_HOME/.cache/nemo/models/whisper"
printf '#!/usr/bin/env bash\n' > "$FAKE_HOME/.local/bin/whisper-cli"
chmod 0755 "$FAKE_HOME/.local/bin/whisper-cli"
printf 'x' > "$FAKE_HOME/.cache/nemo/models/whisper/ggml-base.bin"
env -u XDG_CACHE_HOME HOME="$FAKE_HOME" PATH="/usr/bin:/bin" bash "$ROOT_DIR/scripts/find-whisper.sh" > "$TEMP_DIR/whisper.out" 2>&1 || true
if grep -q 'transcription.model' "$TEMP_DIR/whisper.out"; then fail "find-whisper suggère transcription.model"; fi
grep -Fq 'nemo config asr local set-whisper-cpp-program' "$TEMP_DIR/whisper.out" || fail "find-whisper ne propose pas set-whisper-cpp-program"
grep -Fq 'nemo deps asr-models' "$TEMP_DIR/whisper.out" || fail "find-whisper ne renvoie pas vers nemo deps asr-models"

EMPTY_HOME="$TEMP_DIR/home-empty"
mkdir -p "$EMPTY_HOME"
env -u XDG_CACHE_HOME HOME="$EMPTY_HOME" PATH="/usr/bin:/bin" bash "$ROOT_DIR/scripts/find-whisper.sh" > "$TEMP_DIR/whisper-empty.out" 2>&1 || true
grep -Fq 'nemo deps tools install whisper-cli' "$TEMP_DIR/whisper-empty.out" || fail "find-whisper: commande d'installation absente ou invalide"

# --- gemini-nemo-config.sh : chaque commande est acceptée par Nemo -----------
NEMO_BIN="${NEMO_BIN:-$ROOT_DIR/target/debug/nemo}"
if [[ -x "$NEMO_BIN" ]] && command -v jq >/dev/null 2>&1; then
  G="$TEMP_DIR/gemini"
  mkdir -p "$G/h" "$G/c" "$G/d" "$G/ca" "$G/s" "$G/r" "$G/bin"
  chmod 0700 "$G/r"
  cat > "$G/audit.json" <<'EOF_AUDIT'
{"schema_version":2,"models":[
 {"model":"gemini-3-8-flash","test_status":"success_text","supported_generation_methods":["generateContent"],"free_tier_status":"confirmed_free_tier","nemo_priority":9,"input_token_limit":1000000,"output_token_limit":65536},
 {"model":"gemini-3-8-lite","test_status":"success_text","supported_generation_methods":["generateContent"],"free_tier_status":"confirmed_free_tier","nemo_priority":8,"input_token_limit":1000000,"output_token_limit":8192},
 {"model":"gemini-3-8-mini","test_status":"success_text","supported_generation_methods":["generateContent"],"free_tier_status":"confirmed_free_tier","nemo_priority":7}
]}
EOF_AUDIT
  ln -s "$NEMO_BIN" "$G/bin/nemo"
  run_gemini() {
    (cd "$G" && env -u DISPLAY -u WAYLAND_DISPLAY -u XAUTHORITY -u WAYLAND_SOCKET \
      HOME="$G/h" XDG_CONFIG_HOME="$G/c" XDG_DATA_HOME="$G/d" XDG_CACHE_HOME="$G/ca" \
      XDG_STATE_HOME="$G/s" XDG_RUNTIME_DIR="$G/r" NEMO_NO_UPDATE_CHECK=1 NEMO_NO_ONBOARDING=1 \
      NEMO_VAULT="$G/vault" DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent FAKE_KEY=x \
      PATH="$G/bin:$PATH" bash "$ROOT_DIR/scripts/gemini-nemo-config.sh" \
        --report "$G/audit.json" --api-key-env FAKE_KEY "$@" < <(printf "y\n"))
  }
  run_gemini --dry-run > "$G/dry.out"
  # Le modèle sans limites connues ne déclenche aucun set-model-limits vide.
  if grep -E 'set-model-limits gemini-3-8-mini' "$G/dry.out" | grep -vq -- '--max-'; then
    fail "set-model-limits lancé sans aucune limite"
  fi
  run_gemini > "$G/run.out" 2> "$G/run.err" || { cat "$G/run.err" >&2; fail "gemini-nemo-config.sh a échoué"; }
  grep -Fq 'Configuration terminée' "$G/run.out" || fail "le script n'est pas allé au bout"
else
  printf 'Ignoré : binaire Nemo ou jq absent, contrôle de gemini-nemo-config.sh sauté.\n'
fi

# --- start-from-source.ps1 : la variable du worker est rétablie ---------------
PS1="$ROOT_DIR/scripts/start-from-source.ps1"
grep -Fq 'finally' "$PS1" || fail "start-from-source.ps1 : pas de bloc finally"
grep -Fq '$PreviousWorkerBin' "$PS1" || fail "start-from-source.ps1 ne mémorise pas la valeur d'origine"
grep -Fq '.SYNOPSIS' "$PS1" || fail "start-from-source.ps1 : aide absente"
if command -v pwsh >/dev/null 2>&1; then
  NEMO_PS1="$PS1" pwsh -NoLogo -NoProfile -NonInteractive -Command '[void][scriptblock]::Create((Get-Content -LiteralPath $env:NEMO_PS1 -Raw))' \
    || fail "start-from-source.ps1 : erreur de syntaxe"
fi

printf 'Scripts d aide : OK\n'
