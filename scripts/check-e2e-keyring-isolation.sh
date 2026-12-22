#!/usr/bin/env bash
# Les tests e2e qui peuvent lire ou supprimer une clé du trousseau (profils et
# connexions IA) ne sont hermétiques que sous Linux, où le bus D-Bus est coupé.
# Ils doivent porter #[cfg(target_os = "linux")].
# Un test qui cite `--provider` sans clé (Ollama) peut le dire par un commentaire
# `// keyring: none` juste avant sa fonction : il garde ainsi sa couverture
# macOS et Windows.
set -euo pipefail
cd "$(dirname "$0")/.."

file=crates/nemo-cli/tests/e2e.rs
risky='"(connections|refresh|set-credential|rebind-credential|remove-credential|remove-all-credentials)"|"providers",[[:space:]]*"models"|"providers",[[:space:]]*"?(add|remove)"?|"--provider"'

awk -v risky="$risky" '
function flush() {
  if (name != "" && risky_hit && !linux) {
    printf "%s: le test `%s` touche au trousseau sans #[cfg(target_os = \"linux\")]\n", FILENAME, name
    bad = 1
  }
}
/^(#\[|\/\/)/ { attrs = attrs $0 "\n"; next }
/^fn / {
  flush()
  name = $2; sub(/\(.*/, "", name)
  linux = (attrs ~ /target_os = "linux"/ || attrs ~ /keyring: none/)
  risky_hit = 0; attrs = ""
  next
}
{ if ($0 !~ /^[[:space:]]*\/\//) { attrs = ""; if (name != "" && $0 ~ risky) risky_hit = 1 } }
END { flush(); exit bad }
' "$file" || {
  echo "Ajoutez #[cfg(target_os = \"linux\")] au test, ou retirez la commande qui touche au trousseau." >&2
  exit 1
}
echo "isolation du trousseau e2e : ok"
