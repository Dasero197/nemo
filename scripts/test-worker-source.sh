#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

WORKER_ROOT="$TEMP_DIR/worker source"
FAKE_BIN="$TEMP_DIR/bin"
mkdir -p "$WORKER_ROOT" "$FAKE_BIN"

cat > "$WORKER_ROOT/pyproject.toml" <<'EOF_PYPROJECT'
[project]
name = "nemo-faster-whisper-worker-test-fixture"
version = "0.0.0"
EOF_PYPROJECT
printf 'version = 1\n' > "$WORKER_ROOT/uv.lock"

write_worker() {
  mkdir -p "$WORKER_ROOT/.venv/bin"
  cat > "$WORKER_ROOT/.venv/bin/nemo-faster-whisper-worker" <<'EOF_WORKER'
#!/usr/bin/env bash
case "${1:-}" in
  --version) printf 'nemo-faster-whisper-worker 1.0.0\n' ;;
  --capabilities) printf '{"supported_protocol_versions":[1]}\n' ;;
  --diagnostics) printf '{"ok":true}\n' ;;
  *) exit 2 ;;
esac
EOF_WORKER
  chmod 0755 "$WORKER_ROOT/.venv/bin/nemo-faster-whisper-worker"
}

cat > "$WORKER_ROOT/scripts-setup-placeholder" <<'EOF_SETUP'
#!/usr/bin/env bash
set -Eeuo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
mkdir -p "$ROOT/.venv/bin"
printf 'version = 1\n' > "$ROOT/uv.lock"
printf 'setup was executed\n' > "$ROOT/setup-was-run"
cat > "$ROOT/.venv/bin/nemo-faster-whisper-worker" <<'EOF_WORKER'
#!/usr/bin/env bash
case "${1:-}" in
  --version) printf 'nemo-faster-whisper-worker 1.0.0\n' ;;
  --capabilities) printf '{"supported_protocol_versions":[1]}\n' ;;
  --diagnostics) printf '{"ok":true}\n' ;;
  *) exit 2 ;;
esac
EOF_WORKER
chmod 0755 "$ROOT/.venv/bin/nemo-faster-whisper-worker"
EOF_SETUP
mkdir -p "$WORKER_ROOT/scripts"
mv "$WORKER_ROOT/scripts-setup-placeholder" "$WORKER_ROOT/scripts/setup-dev.sh"
chmod 0755 "$WORKER_ROOT/scripts/setup-dev.sh"

cat > "$FAKE_BIN/cargo" <<'EOF_CARGO'
#!/usr/bin/env bash
set -Eeuo pipefail
if [[ "${NEMO_TEST_CARGO_MODE:-start}" == "start" ]]; then
  printf '%s\n' "${NEMO_FASTER_WHISPER_WORKER_BIN:-}" > "$NEMO_TEST_CAPTURE"
  printf '%s\n' "$@" >> "$NEMO_TEST_CAPTURE"
  pwd -P > "$NEMO_TEST_CAPTURE.cwd"
  exit 0
fi
mkdir -p "$CARGO_TARGET_DIR/release"
cat > "$CARGO_TARGET_DIR/release/nemo" <<'EOF_NEMO'
#!/usr/bin/env bash
if [[ "${1:-}" == "--version" ]]; then
  printf 'nemo test-fixture\n'
fi
EOF_NEMO
chmod 0755 "$CARGO_TARGET_DIR/release/nemo"
EOF_CARGO
cat > "$FAKE_BIN/rustc" <<'EOF_RUSTC'
#!/usr/bin/env bash
exit 0
EOF_RUSTC
chmod 0755 "$FAKE_BIN/cargo" "$FAKE_BIN/rustc"

write_worker
NEMO_TEST_CAPTURE="$TEMP_DIR/start-capture" \
  NEMO_TEST_CARGO_MODE=start \
  PATH="$FAKE_BIN:$PATH" \
  "$ROOT_DIR/scripts/start-from-source.sh" \
    --worker-source "$WORKER_ROOT" -- doctor
[[ "$(head -n 1 "$TEMP_DIR/start-capture")" == "$WORKER_ROOT/.venv/bin/nemo-faster-whisper-worker" ]]
grep -Fxq doctor "$TEMP_DIR/start-capture"

# Le dossier d'appel est conservé : un chemin relatif donné à Nemo doit rester
# relatif à ce dossier, pas à la racine du dépôt.
CALLER_DIR="$TEMP_DIR/caller dir"
mkdir -p "$CALLER_DIR"
(
  cd "$CALLER_DIR"
  NEMO_TEST_CAPTURE="$TEMP_DIR/cwd-capture" \
    NEMO_TEST_CARGO_MODE=start \
    PATH="$FAKE_BIN:$PATH" \
    "$ROOT_DIR/scripts/start-from-source.sh" \
      --worker-source "$WORKER_ROOT" -- transcribe recording.wav
)
[[ "$(cat "$TEMP_DIR/cwd-capture.cwd")" == "$(cd "$CALLER_DIR" && pwd -P)" ]]
grep -Fxq "$ROOT_DIR/Cargo.toml" "$TEMP_DIR/cwd-capture"
grep -Fxq recording.wav "$TEMP_DIR/cwd-capture"

rm -rf "$WORKER_ROOT/.venv"
rm -f "$WORKER_ROOT/uv.lock"
NEMO_TEST_CAPTURE="$TEMP_DIR/setup-capture" \
  NEMO_TEST_CARGO_MODE=start \
  PATH="$FAKE_BIN:$PATH" \
  "$ROOT_DIR/scripts/start-from-source.sh" \
    --worker-source "$WORKER_ROOT" --setup-worker -- doctor
test -f "$WORKER_ROOT/setup-was-run"
grep -Fxq doctor "$TEMP_DIR/setup-capture"

if [[ "$(uname -s)" == Linux ]]; then
  TEST_HOME="$TEMP_DIR/home"
  mkdir -p "$TEST_HOME"
  HOME="$TEST_HOME" \
    CARGO_TARGET_DIR="$TEMP_DIR/target" \
    NEMO_TEST_CARGO_MODE=install \
    PATH="$FAKE_BIN:$PATH" \
    "$ROOT_DIR/scripts/install-from-source.sh" \
      --worker-source "$WORKER_ROOT" --no-path
  "$TEST_HOME/.local/bin/nemo-faster-whisper-worker" --version \
    | grep -Fq 'nemo-faster-whisper-worker 1.0.0'
  "$TEST_HOME/.local/bin/nemo" --version | grep -Fq 'nemo test-fixture'

  # A second source install may refresh only a launcher carrying Nemo's marker.
  HOME="$TEST_HOME" \
    CARGO_TARGET_DIR="$TEMP_DIR/target" \
    NEMO_TEST_CARGO_MODE=install \
    PATH="$FAKE_BIN:$PATH" \
    "$ROOT_DIR/scripts/install-from-source.sh" \
      --worker-source "$WORKER_ROOT" --no-path
fi

printf 'Worker source development/install smoke tests: OK\n'
