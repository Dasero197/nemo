#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"

fail() {
  printf 'ERREUR build local Nemo : %s\n' "$*" >&2
  exit 1
}

info() {
  printf '\n==> %s\n' "$*"
}

LAB_DIR="$ROOT_DIR/docker/dependency-lab"
BUILDER_DOCKERFILE="$LAB_DIR/Dockerfile.builder"
BUILD_ROOT="${NEMO_LAB_BUILD_ROOT:-$ROOT_DIR/target/dependency-lab/local-build}"
case "$BUILD_ROOT" in
  "$ROOT_DIR"/*) BUILD_ROOT_REL="${BUILD_ROOT#"$ROOT_DIR"/}" ;;
  *) fail "le répertoire de build doit rester dans le dépôt : $BUILD_ROOT" ;;
esac
TARGET_DIR="$BUILD_ROOT/cargo-target"
PACKAGE_ROOT="$BUILD_ROOT/package"
BUNDLE="$BUILD_ROOT/nemo-local-linux-x86_64.tar.gz"
CHECKSUM_FILE="$BUNDLE.sha256"
BUILDER_TAG="${NEMO_LAB_BUILDER_IMAGE:-local/nemo-dependency-lab-builder:ubuntu-24.04-$(id -u)-$(id -g)}"
CARGO_REGISTRY_VOLUME="${NEMO_LAB_CARGO_REGISTRY_VOLUME:-nemo-dependency-lab-cargo-registry}"
CARGO_GIT_VOLUME="${NEMO_LAB_CARGO_GIT_VOLUME:-nemo-dependency-lab-cargo-git}"
RUSTUP_VOLUME="${NEMO_LAB_RUSTUP_VOLUME:-nemo-dependency-lab-rustup-home}"

for tool in docker git install mkdir rm tar sed head awk; do
  command -v "$tool" >/dev/null 2>&1 || fail "outil requis absent : $tool"
done

docker info >/dev/null 2>&1 || fail 'le démon Docker ne répond pas'
[[ -f "$ROOT_DIR/Cargo.toml" && -f "$ROOT_DIR/Cargo.lock" ]] || fail 'Cargo.toml ou Cargo.lock absent'
[[ -f "$ROOT_DIR/rust-toolchain.toml" ]] || fail 'rust-toolchain.toml absent'
[[ -f "$BUILDER_DOCKERFILE" ]] || fail "Dockerfile builder absent : $BUILDER_DOCKERFILE"

SUPPORT_SCRIPTS=(
  install-whisper.cpp.sh
  download-whisper-model.sh
  install-whisper.ps1
  download-whisper-model.ps1
  install-github-release-binary.sh
)
for script_name in "${SUPPORT_SCRIPTS[@]}"; do
  [[ -f "$ROOT_DIR/scripts/$script_name" ]] || fail "script de support absent : scripts/$script_name"
done

mkdir -p "$BUILD_ROOT"

if [[ "$(id -u)" == 0 ]]; then
  BUILDER_HOME=/root
else
  BUILDER_HOME=/home/builder
fi

info "Construction du builder Linux compatible Ubuntu 24.04"
docker build \
  --platform linux/amd64 \
  --build-arg "BUILDER_UID=$(id -u)" \
  --build-arg "BUILDER_GID=$(id -g)" \
  --build-arg "BUILDER_HOME=$BUILDER_HOME" \
  --tag "$BUILDER_TAG" \
  --file "$BUILDER_DOCKERFILE" \
  "$LAB_DIR"

info 'Préparation des caches Cargo persistants'
docker volume create "$CARGO_REGISTRY_VOLUME" >/dev/null
docker volume create "$CARGO_GIT_VOLUME" >/dev/null
docker volume create "$RUSTUP_VOLUME" >/dev/null

info 'Compilation unique du binaire Nemo depuis le dépôt local'
docker run --rm \
  --platform linux/amd64 \
  --volume "$ROOT_DIR:/workspace" \
  --volume "$CARGO_REGISTRY_VOLUME:$BUILDER_HOME/.cargo/registry" \
  --volume "$CARGO_GIT_VOLUME:$BUILDER_HOME/.cargo/git" \
  --volume "$RUSTUP_VOLUME:$BUILDER_HOME/.rustup" \
  --workdir /workspace \
  --env "CARGO_TARGET_DIR=/workspace/$BUILD_ROOT_REL/cargo-target" \
  "$BUILDER_TAG" \
  bash -lc 'set -Eeuo pipefail; rustup update stable --no-self-update; cargo build --release --locked -p nemo-cli --bin nemo'

BUILT_BINARY="$TARGET_DIR/release/nemo"
[[ -f "$BUILT_BINARY" && -x "$BUILT_BINARY" ]] || fail "binaire attendu absent ou non exécutable : $BUILT_BINARY"

info 'Assemblage du bundle local au format de la release GitHub'
rm -rf -- "$PACKAGE_ROOT"
mkdir -p \
  "$PACKAGE_ROOT/nemo/config" \
  "$PACKAGE_ROOT/nemo/scripts"

install -m 0755 "$BUILT_BINARY" "$PACKAGE_ROOT/nemo/nemo"
install -m 0644 "$ROOT_DIR/config/defaults.json" "$PACKAGE_ROOT/nemo/config/defaults.json"
for script_name in "${SUPPORT_SCRIPTS[@]}"; do
  install -m 0644 "$ROOT_DIR/scripts/$script_name" "$PACKAGE_ROOT/nemo/scripts/$script_name"
done

VERSION="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)"
REVISION="unknown"
WORKTREE_STATE="unavailable"
if git -C "$ROOT_DIR" rev-parse --verify HEAD >/dev/null 2>&1; then
  REVISION="$(git -C "$ROOT_DIR" rev-parse --short HEAD)"
  if [[ -n "$(git -C "$ROOT_DIR" status --porcelain --untracked-files=normal)" ]]; then
    WORKTREE_STATE='dirty (includes local modifications)'
  else
    WORKTREE_STATE='clean'
  fi
fi
{
  printf 'Nemo local dependency-lab build\n'
  printf 'Version: %s\n' "${VERSION:-unknown}"
  printf 'Git revision: %s\n' "$REVISION"
  printf 'Source worktree: %s\n' "$WORKTREE_STATE"
  printf 'Build target: x86_64-unknown-linux-gnu\n'
  printf 'Builder: Ubuntu 24.04 (linux/amd64)\n'
} > "$PACKAGE_ROOT/nemo/BUILD-INFO.txt"

rm -f -- "$BUNDLE" "$CHECKSUM_FILE"
tar -czf "$BUNDLE" -C "$PACKAGE_ROOT" nemo
if command -v sha256sum >/dev/null 2>&1; then
  (cd "$BUILD_ROOT" && sha256sum "$(basename -- "$BUNDLE")" > "$(basename -- "$CHECKSUM_FILE")")
elif command -v shasum >/dev/null 2>&1; then
  (cd "$BUILD_ROOT" && shasum -a 256 "$(basename -- "$BUNDLE")" > "$(basename -- "$CHECKSUM_FILE")")
else
  fail 'sha256sum ou shasum est requis pour calculer la somme du bundle'
fi

info 'Build local prêt'
printf 'Binaire : %s\n' "$BUILT_BINARY"
printf 'Bundle  : %s\n' "$BUNDLE"
printf 'SHA-256 : %s\n' "$(awk '{print $1}' "$CHECKSUM_FILE")"
printf '\nDémarre des conteneurs neufs avec :\n'
printf '  ./scripts/dependency-lab.sh local-start ubuntu fedora arch\n'
