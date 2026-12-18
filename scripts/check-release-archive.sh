#!/usr/bin/env bash
set -Eeuo pipefail

# Teste une archive Unix de release telle qu'un utilisateur la reçoit :
# extraite ailleurs, elle contient le binaire et ses fichiers, et le binaire
# démarre en annonçant la version attendue.
# Usage : scripts/check-release-archive.sh <archive.tar.gz> <version>
# Utilisé par le workflow de release, sur la plateforme de l'archive.

fail() {
  printf '::error::%s\n' "$*" >&2
  exit 1
}

[[ $# -eq 2 ]] || { printf 'Usage : %s <archive.tar.gz> <version>\n' "$0" >&2; exit 2; }
ASSET="$1"
VERSION="$2"
[[ -f "$ASSET" ]] || fail "archive absente : $ASSET"

check_dir="$(mktemp -d)"
trap 'rm -rf -- "$check_dir"' EXIT
tar -xzf "$ASSET" -C "$check_dir"
for file in nemo LICENSE config/defaults.json licenses/fonts/Inter-LICENSE.txt licenses/fonts/DejaVu-LICENSE.txt; do
  [[ -f "$check_dir/nemo/$file" ]] || fail "$file absent de $ASSET"
done
output="$(NEMO_NO_UPDATE_CHECK=1 "$check_dir/nemo/nemo" --version)"
printf '%s\n' "$output"
[[ "$output" == *"$VERSION"* ]] || fail "version inattendue : $output (attendu $VERSION)"
NEMO_NO_UPDATE_CHECK=1 "$check_dir/nemo/nemo" discover --json >/dev/null
