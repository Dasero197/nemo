#!/usr/bin/env bash
# Vérifie que check-e2e-keyring-isolation.sh refuse une commande du trousseau
# dans un test marqué `// keyring: none`, accepte `--provider` seul et `doc refresh`
# (qui ne touche pas au trousseau), et refuse `providers refresh`.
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

cat > "$dir/doc-refresh.rs" <<'EOF'
#[test]
fn doc_refresh_alone() {
    run(&["doc", "refresh", "ressource", "--yes"]);
    run(&["doc",   "refresh"]);
}
EOF
cat > "$dir/providers-refresh.rs" <<'EOF'
#[test]
fn provider_refresh() {
    run(&["config", "providers", "refresh", "profil"]);
}
EOF
cat > "$dir/providers-refresh-split.rs" <<'EOF'
#[test]
fn provider_refresh_split() {
    run(&[
        "config",
        "providers",
        "refresh",
    ]);
}
EOF
cat > "$dir/both.rs" <<'EOF'
#[test]
fn both() {
    run(&["doc", "refresh", "ressource"]);
    run(&["config", "providers", "refresh", "profil"]);
}
EOF

if scripts/check-e2e-keyring-isolation.sh "$dir/strong.rs" >/dev/null 2>&1; then
  echo "échec : une commande du trousseau passe sous « keyring: none »" >&2
  exit 1
fi
scripts/check-e2e-keyring-isolation.sh "$dir/doc-refresh.rs" >/dev/null
for refused in providers-refresh providers-refresh-split both; do
  if scripts/check-e2e-keyring-isolation.sh "$dir/$refused.rs" >/dev/null 2>&1; then
    echo "échec : « $refused » passe sans #[cfg(target_os = \"linux\")]" >&2
    exit 1
  fi
done
scripts/check-e2e-keyring-isolation.sh "$dir/weak.rs" >/dev/null
scripts/check-e2e-keyring-isolation.sh "$dir/linux.rs" >/dev/null
scripts/check-e2e-keyring-isolation.sh >/dev/null
echo "test de l'isolation du trousseau : ok"
