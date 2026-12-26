#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf -- "$TEMP_DIR"
}
trap cleanup EXIT

fail() {
  printf 'ERREUR test dependency-lab : %s\n' "$*" >&2
  exit 1
}

assert_file() {
  [[ -f "$1" ]] || fail "fichier attendu absent : $1"
}

assert_contains() {
  grep -Fq -- "$2" "$1" || fail "texte absent de $1 : $2"
}

assert_not_contains() {
  if grep -Fq -- "$2" "$1"; then
    fail "texte inattendu dans $1 : $2"
  fi
}

bash -n \
  "$ROOT_DIR/scripts/dependency-lab.sh" \
  "$ROOT_DIR/scripts/dependency-lab-build-local.sh" \
  "$ROOT_DIR/scripts/test-dependency-lab.sh" \
  "$ROOT_DIR/docker/dependency-lab/install-local-bundle.sh"

"$ROOT_DIR/scripts/dependency-lab.sh" help > "$TEMP_DIR/help.txt"
assert_contains "$TEMP_DIR/help.txt" 'local-build'
assert_contains "$TEMP_DIR/help.txt" 'local-start'
assert_contains "$TEMP_DIR/help.txt" 'local-shell'

# `clean` doit réellement supprimer les images : les services portent un nom
# d'image personnalisé, que `--rmi local` laisse en place.
STUB_BIN="$TEMP_DIR/stub-bin"
mkdir -p "$STUB_BIN"
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "$*" >> "%s/docker.log"\n' "$TEMP_DIR" > "$STUB_BIN/docker"
chmod 0755 "$STUB_BIN/docker"
PATH="$STUB_BIN:$PATH" "$ROOT_DIR/scripts/dependency-lab.sh" clean >/dev/null
assert_contains "$TEMP_DIR/docker.log" '--rmi all'
assert_not_contains "$TEMP_DIR/docker.log" '--rmi local'

# Le builder s'exécute avec les UID/GID numériques de l'hôte. Il ne doit pas
# créer un compte nommé dont l'UID peut déjà exister dans ubuntu:24.04.
BUILDER_DOCKERFILE="$ROOT_DIR/docker/dependency-lab/Dockerfile.builder"
assert_contains "$BUILDER_DOCKERFILE" 'ENV HOME=${BUILDER_HOME}'
assert_contains "$BUILDER_DOCKERFILE" 'USER ${BUILDER_UID}:${BUILDER_GID}'
assert_not_contains "$BUILDER_DOCKERFILE" 'useradd --'
assert_not_contains "$BUILDER_DOCKERFILE" 'groupadd --'

# Construit une archive de test conforme au format du bundle local.
FAKE_PACKAGE="$TEMP_DIR/fake-package"
mkdir -p "$FAKE_PACKAGE/nemo/config"
cat > "$FAKE_PACKAGE/nemo/nemo" <<'NEMO'
#!/usr/bin/env bash
printf 'Nemo 0.6.0 (test bundle)\n'
NEMO
chmod 0755 "$FAKE_PACKAGE/nemo/nemo"
printf '{}\n' > "$FAKE_PACKAGE/nemo/config/defaults.json"
printf 'test build info\n' > "$FAKE_PACKAGE/nemo/BUILD-INFO.txt"
FAKE_BUNDLE="$TEMP_DIR/nemo-local-linux-x86_64.tar.gz"
tar -czf "$FAKE_BUNDLE" -C "$FAKE_PACKAGE" nemo

# Teste le véritable installateur local dans un HOME temporaire.
FAKE_HOME="$TEMP_DIR/home"
mkdir -p "$FAKE_HOME"
env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME \
  HOME="$FAKE_HOME" XDG_CACHE_HOME="$FAKE_HOME/.cache" \
  "$ROOT_DIR/docker/dependency-lab/install-local-bundle.sh" "$FAKE_BUNDLE" \
  > "$TEMP_DIR/install-output.txt"
assert_file "$FAKE_HOME/.local/bin/nemo"
assert_file "$FAKE_HOME/.local/share/nemo/defaults.json"
assert_file "$FAKE_HOME/.local/share/nemo/local-build-info.txt"
[[ -x "$FAKE_HOME/.local/bin/nemo" ]] || fail 'le binaire local installé n’est pas exécutable'
assert_contains "$TEMP_DIR/install-output.txt" 'Nemo 0.6.0'

# Un tar contenant un chemin de traversal doit être refusé avant extraction.
EVIL_BUNDLE="$TEMP_DIR/evil.tar.gz"
python3 - "$EVIL_BUNDLE" <<'PYTAR'
import io
import sys
import tarfile

with tarfile.open(sys.argv[1], "w:gz") as archive:
    payload = b"do not extract\n"
    entry = tarfile.TarInfo("nemo/../../escaped")
    entry.size = len(payload)
    archive.addfile(entry, io.BytesIO(payload))
PYTAR
if env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME \
  HOME="$FAKE_HOME" XDG_CACHE_HOME="$FAKE_HOME/.cache" \
  "$ROOT_DIR/docker/dependency-lab/install-local-bundle.sh" "$EVIL_BUNDLE" \
  > "$TEMP_DIR/evil-output.txt" 2>&1; then
  fail 'une archive contenant un chemin de traversal a été acceptée'
fi
[[ ! -e "$TEMP_DIR/escaped" ]] || fail 'le chemin de traversal a créé un fichier hors staging'

# Docker simulé : valide les commandes d'orchestration sans démon Docker.
MOCK_BIN="$TEMP_DIR/mock-bin"
mkdir -p "$MOCK_BIN"
cat > "$MOCK_BIN/docker" <<'DOCKER'
#!/usr/bin/env bash
set -Eeuo pipefail
printf '%q ' "$@" >> "${MOCK_DOCKER_LOG:?}"
printf '\n' >> "$MOCK_DOCKER_LOG"

case "${1:-}" in
  info) exit 0 ;;
  compose)
    [[ "${2:-}" == version ]] && exit 0
    exit 0
    ;;
  build) exit 0 ;;
  volume)
    [[ "${2:-}" == create ]] && printf '%s\n' "${3:-mock-volume}"
    exit 0
    ;;
  run)
    workspace=''
    target_dir=''
    args=("$@")
    for ((i = 1; i < ${#args[@]}; i++)); do
      case "${args[$i]}" in
        --volume)
          value="${args[$((i + 1))]}"
          [[ "$value" == *:/workspace ]] && workspace="${value%:/workspace}"
          ;;
        --env)
          value="${args[$((i + 1))]}"
          [[ "$value" == CARGO_TARGET_DIR=/workspace/* ]] && target_dir="${value#CARGO_TARGET_DIR=/workspace/}"
          ;;
      esac
    done
    if [[ -n "$workspace" && -n "$target_dir" ]]; then
      destination="$workspace/$target_dir/release/nemo"
      mkdir -p "$(dirname -- "$destination")"
      cat > "$destination" <<'NEMO'
#!/usr/bin/env bash
printf 'Nemo 0.6.0 (mock local build)\n'
NEMO
      chmod 0755 "$destination"
    fi
    printf 'mock-container-id\n'
    exit 0
    ;;
  cp|exec|rm) exit 0 ;;
  inspect) printf 'true\n'; exit 0 ;;
  ps) printf 'NAMES STATUS IMAGE\n'; exit 0 ;;
  *) exit 0 ;;
esac
DOCKER
chmod 0755 "$MOCK_BIN/docker"

TEST_BUILD_ROOT="$ROOT_DIR/target/dependency-lab-test-$BASHPID"
TEST_BUNDLE="$TEST_BUILD_ROOT/nemo-local-linux-x86_64.tar.gz"
export MOCK_DOCKER_LOG="$TEMP_DIR/docker.log"
: > "$MOCK_DOCKER_LOG"

PATH="$MOCK_BIN:$PATH" \
NEMO_LAB_BUILD_ROOT="$TEST_BUILD_ROOT" \
NEMO_LAB_LOCAL_BUNDLE="$TEST_BUNDLE" \
  "$ROOT_DIR/scripts/dependency-lab-build-local.sh" > "$TEMP_DIR/build-output.txt"
assert_file "$TEST_BUNDLE"
assert_file "$TEST_BUNDLE.sha256"
assert_contains "$MOCK_DOCKER_LOG" 'BUILDER_UID='
assert_contains "$MOCK_DOCKER_LOG" 'BUILDER_GID='
assert_not_contains "$MOCK_DOCKER_LOG" 'BUILDER_USER='
# Liste lue une fois : avec pipefail, `tar | grep -q` échoue au hasard (SIGPIPE de tar
# quand grep s'arrête au premier résultat).
tar -tzf "$TEST_BUNDLE" > "$TEMP_DIR/bundle-entries.txt"
grep -Fq 'nemo/nemo' "$TEMP_DIR/bundle-entries.txt" || fail 'le bundle local ne contient pas le binaire'
grep -Fq 'nemo/config/defaults.json' "$TEMP_DIR/bundle-entries.txt" || fail 'le bundle local ne contient pas defaults.json'

PATH="$MOCK_BIN:$PATH" \
MOCK_DOCKER_LOG="$MOCK_DOCKER_LOG" \
NEMO_LAB_LOCAL_BUNDLE="$TEST_BUNDLE" \
  "$ROOT_DIR/scripts/dependency-lab.sh" local-start ubuntu fedora arch \
  > "$TEMP_DIR/local-start-output.txt"
for distro in ubuntu fedora arch; do
  assert_contains "$MOCK_DOCKER_LOG" "nemo-dependency-lab-local-$distro"
done

PATH="$MOCK_BIN:$PATH" MOCK_DOCKER_LOG="$MOCK_DOCKER_LOG" \
  "$ROOT_DIR/scripts/dependency-lab.sh" local-shell ubuntu >/dev/null
PATH="$MOCK_BIN:$PATH" MOCK_DOCKER_LOG="$MOCK_DOCKER_LOG" \
  "$ROOT_DIR/scripts/dependency-lab.sh" local-status >/dev/null
PATH="$MOCK_BIN:$PATH" MOCK_DOCKER_LOG="$MOCK_DOCKER_LOG" \
  "$ROOT_DIR/scripts/dependency-lab.sh" local-stop >/dev/null

assert_contains "$MOCK_DOCKER_LOG" 'nemo-dependency-lab-local-ubuntu'
assert_contains "$MOCK_DOCKER_LOG" 'nemo-dependency-lab-local-fedora'
assert_contains "$MOCK_DOCKER_LOG" 'nemo-dependency-lab-local-arch'

rm -rf -- "$TEST_BUILD_ROOT"
printf 'Laboratoire de dépendances : tests local-build, bundle, installation et orchestration réussis.\n'
