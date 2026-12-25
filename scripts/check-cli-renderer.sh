#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

# Aucune crate Nemo ne doit écrire directement avec les macros natives. Le binaire CLI
# expose uniquement les macros nemo_* qui délèguent à cli::output.
if grep -RInE '(^|[^[:alnum:]_])(print|println|eprint|eprintln)![[:space:]]*[(]' \
  crates --include='*.rs'; then
  fail 'macro Rust native d’écriture terminal détectée dans le workspace.'
fi

# Les seuls accès explicites à stdout/stderr sont l'implémentation du renderer,
# les adaptateurs qui lui transmettent un handle, les détections TTY et le canal tracing.
while IFS= read -r file; do
  case "$file" in
    crates/nemo-cli/src/cli/output.rs|\
    crates/nemo-cli/src/cli/logging.rs|\
    crates/nemo-cli/src/cli/interactions.rs|\
    crates/nemo-cli/src/cli/configuration.rs|\
    crates/nemo-cli/src/cli/configuration/*.rs|\
    crates/nemo-cli/src/cli/dispatch.rs|\
    crates/nemo-cli/src/cli/dispatch/*.rs|\
    crates/nemo-cli/src/cli/handlers/record.rs|\
    crates/nemo-cli/src/cli/support.rs|\
    crates/nemo-cli/src/cli/terminal.rs|\
    crates/nemo-cli/src/history.rs)
      ;;
    *)
      fail "accès direct à stdout/stderr hors de la façade autorisée : $file"
      ;;
  esac
done < <(grep -RIlE '(std::)?io::(stdout|stderr)[[:space:]]*[(]' crates --include='*.rs' || true)

# L'ancien renderer CLI et le champ JSON de compatibilité ne doivent pas revenir.
if grep -RInE 'json_compat' crates/nemo-cli/src crates/nemo-core/src/presentation; then
  fail 'ancien champ JSON de compatibilité détecté.'
fi
if grep -RInE 'compatible_presentation|render_wrapped_table|render_pretty|crate::pretty::|mod pretty;|pub fn render_(table|value)' \
  crates/nemo-cli/src; then
  fail 'ancien renderer local du CLI détecté.'
fi

if grep -RInE '(^|[[:space:]])(pub([[:space:]]+\([^)]*\))?[[:space:]]+)?(async[[:space:]]+)?fn[[:space:]]+print_[[:alnum:]_]+' \
  crates/nemo-cli/src --include='*.rs'; then
  fail 'helper print_* détecté : construire un PresentationModel et déléguer à cli::output.'
fi

while IFS= read -r file; do
  case "$file" in
    crates/nemo-cli/src/cli/output.rs|\
    crates/nemo-cli/src/cli/support.rs|\
    crates/nemo-cli/src/tests.rs)
      # support.rs and tests.rs reference the renderers only inside test modules.
      ;;
    *)
      fail "renderer Pretty/JSON instancié hors de la façade centrale : $file"
      ;;
  esac
done < <(grep -RIlE '\b(PrettyRenderer|JsonRenderer)\b' crates/nemo-cli/src --include='*.rs' || true)

printf 'Contrat de sortie respecté : renderer unique, aucun print natif ni ancien renderer CLI.\n'
