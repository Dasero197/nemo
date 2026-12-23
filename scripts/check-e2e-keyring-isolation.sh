#!/usr/bin/env bash
# Les tests e2e qui peuvent lire ou supprimer une clé du trousseau (profils et
# connexions IA) ne sont hermétiques que sous Linux, où le bus D-Bus est coupé.
# Ils doivent porter #[cfg(target_os = "linux")].
# Un test qui cite `--provider` sans clé (Ollama) peut le dire par un commentaire
# `// keyring: none` juste avant sa fonction : il garde ainsi sa couverture
# macOS et Windows. Ce marqueur ne dispense que de `--provider` : toute autre
# commande du trousseau dans ce test reste refusée.
# Argument facultatif : le fichier de tests à contrôler (défaut : e2e.rs).
set -euo pipefail
cd "$(dirname "$0")/.."

file=${1:-crates/nemo-cli/tests/e2e.rs}
strong='"(connections|refresh|set-credential|rebind-credential|remove-credential|remove-all-credentials)"|"providers",[[:space:]]*"models"|"providers",[[:space:]]*"?(add|remove)"?'
weak='"--provider"'

awk -v strong="$strong" -v weak="$weak" '
function flush() {
  if (name != "" && !linux && (strong_hit || (weak_hit && !no_key))) {
    printf "%s: le test `%s` touche au trousseau sans #[cfg(target_os = \"linux\")]\n", FILENAME, name
    bad = 1
  }
}
/^(#\[|\/\/)/ { attrs = attrs $0 "\n"; next }
/^fn / {
  flush()
  name = $2; sub(/\(.*/, "", name)
  linux = (attrs ~ /target_os = "linux"/)
  no_key = (attrs ~ /keyring: none/)
  strong_hit = 0; weak_hit = 0; attrs = ""
  next
}
# `nemo doc refresh` actualise un original et ne touche pas au trousseau : sa forme est
# retirée de la ligne avant de chercher le mot `refresh` des profils IA.
{ if ($0 !~ /^[[:space:]]*\/\//) { attrs = ""; if (name != "") { line = $0; gsub(/"doc",[[:space:]]*"refresh"/, "", line); if (line ~ strong) strong_hit = 1; if ($0 ~ weak) weak_hit = 1 } } }
END { flush(); exit bad }
' "$file" || {
  echo "Ajoutez #[cfg(target_os = \"linux\")] au test, ou retirez la commande qui touche au trousseau." >&2
  exit 1
}
echo "isolation du trousseau e2e : ok"
