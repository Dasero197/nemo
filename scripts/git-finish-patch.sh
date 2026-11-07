#!/usr/bin/env bash
set -Eeuo pipefail

if [[ $# -lt 1 ]]; then
  echo "Usage: $0 \"type(scope): message\"" >&2
  exit 2
fi
MESSAGE="$*"
ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

[[ "$MESSAGE" =~ ^(feat|fix|refactor|test|docs|build|ci|chore|perf|security)(\([a-z0-9-]+\))?:\ .+ ]] || {
  echo "Message de commit non conforme. Exemple: feat(domain): add course invariant" >&2
  exit 2
}

cargo fmt --all -- --check
git diff --check
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features

git add -A
git diff --cached --check
if git diff --cached --quiet; then
  echo "Aucun changement à committer." >&2
  exit 1
fi
git commit -m "$MESSAGE"
printf '\nPatch committé: '
git log -1 --oneline
