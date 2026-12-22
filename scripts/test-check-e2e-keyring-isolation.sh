#!/usr/bin/env bash
# Vérifie que check-e2e-keyring-isolation.sh refuse une commande du trousseau
# dans un test marqué `// keyring: none`, et accepte `--provider` seul.
set -euo pipefail
cd "$(dirname "$0")/.."

dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT

cat > "$dir/strong.rs" <<'EOF'
// keyring: none
#[test]
fn without_a_key() {
    run(&["--provider", "local"]);
    run(&["providers", "remove-all-credentials"]);
    run(&["remove-all-credentials"]);
}
EOF
cat > "$dir/weak.rs" <<'EOF'
// keyring: none
#[test]
fn without_a_key() {
    run(&["--provider", "local"]);
}
EOF
cat > "$dir/linux.rs" <<'EOF'
#[cfg(target_os = "linux")]
#[test]
fn with_a_key() {
    run(&["remove-all-credentials"]);
}
EOF

if scripts/check-e2e-keyring-isolation.sh "$dir/strong.rs" >/dev/null 2>&1; then
  echo "échec : une commande du trousseau passe sous « keyring: none »" >&2
  exit 1
fi
scripts/check-e2e-keyring-isolation.sh "$dir/weak.rs" >/dev/null
scripts/check-e2e-keyring-isolation.sh "$dir/linux.rs" >/dev/null
scripts/check-e2e-keyring-isolation.sh >/dev/null
echo "test de l'isolation du trousseau : ok"
