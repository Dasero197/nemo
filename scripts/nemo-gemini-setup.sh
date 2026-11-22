#!/usr/bin/env bash
# Configure deux profils Gemini dans Nemo en demandant la clé une seule fois.
# À SOURCER pour conserver API_KEY dans le shell courant :
#   source ./nemo-gemini-setup.sh

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  printf 'Ce script doit être sourcé pour conserver API_KEY dans le terminal courant.\n' >&2
  printf 'Utilisation : source %q\n' "$0" >&2
  exit 2
fi

if ! command -v nemo >/dev/null 2>&1; then
  printf 'Erreur : la commande nemo est introuvable dans le PATH.\n' >&2
  return 1
fi

# Vérifier que cette version de Nemo sait référencer une variable d'environnement.
_add_help=$(nemo config providers add --help 2>&1) || {
  printf 'Erreur : impossible de lire l’aide de "nemo config providers add".\n' >&2
  return 1
}
if ! grep -q -- '--api-key-env' <<<"$_add_help"; then
  printf 'Erreur : cette version de Nemo ne propose pas --api-key-env.\n' >&2
  printf 'Aucun profil n’a été modifié.\n' >&2
  return 1
fi
unset _add_help

printf 'Clé Google AI Studio (saisie masquée) : '
IFS= read -r -s API_KEY
printf '\n'
if [[ -z "$API_KEY" ]]; then
  printf 'Erreur : la clé API est vide. Aucun profil n’a été modifié.\n' >&2
  unset API_KEY
  return 1
fi
export API_KEY

_run_nemo() {
  printf '\n$ nemo'
  printf ' %q' "$@"
  printf '\n'
  command nemo "$@"
}

printf '\n=== 1/6 — Profil principal : Gemini 3.5 Flash-Lite ===\n'
if ! _run_nemo config providers add gemini35-flash-lite \
  --kind gemini \
  --model gemini-3.5-flash-lite \
  --api-key-env API_KEY \
  --timeout-seconds 180 \
  --max-output-tokens 8192 \
  --temperature 0.2 \
  --default; then
  printf '\nÉchec de création/mise à jour du profil principal. API_KEY reste exportée dans ce terminal.\n' >&2
  return 1
fi

printf '\n=== 2/6 — Limite de contexte du profil principal ===\n'
if ! _run_nemo config providers set-context-limit gemini35-flash-lite \
  --tokens 1048576 --yes --no-interactive; then
  printf '\nÉchec du réglage du contexte principal. API_KEY reste exportée.\n' >&2
  return 1
fi

printf '\n=== 3/6 — Profil de secours : Gemini 3.1 Flash-Lite ===\n'
if ! _run_nemo config providers add gemini31-flash-lite \
  --kind gemini \
  --model gemini-3.1-flash-lite \
  --api-key-env API_KEY \
  --timeout-seconds 180 \
  --max-output-tokens 8192 \
  --temperature 0.2; then
  printf '\nÉchec de création/mise à jour du profil de secours. API_KEY reste exportée.\n' >&2
  return 1
fi

printf '\n=== 4/6 — Limite de contexte du profil de secours ===\n'
if ! _run_nemo config providers set-context-limit gemini31-flash-lite \
  --tokens 1048576 --yes --no-interactive; then
  printf '\nÉchec du réglage du contexte de secours. API_KEY reste exportée.\n' >&2
  return 1
fi

printf '\n=== 5/6 — Chaîne de fallback ===\n'
if ! _run_nemo config providers set-fallbacks gemini35-flash-lite \
  --fallback gemini31-flash-lite --yes --no-interactive; then
  printf '\nÉchec de configuration du fallback. API_KEY reste exportée.\n' >&2
  return 1
fi

printf '\n=== 6/6 — Vérification des profils ===\n'
if ! _run_nemo config providers list; then
  printf '\nLa configuration a été écrite, mais la vérification a échoué.\n' >&2
  return 1
fi

printf '\nConfiguration terminée.\n'
printf 'Les deux profils référencent la variable API_KEY ; la clé n’a pas été écrite dans la configuration Nemo.\n'
printf 'API_KEY reste exportée dans le terminal courant. Pour la supprimer : unset API_KEY\n'
printf 'Pour réutiliser Nemo dans un autre terminal, relance ce script avec : source %q\n' "$BASH_SOURCE"
