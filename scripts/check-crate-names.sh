#!/usr/bin/env bash
set -Eeuo pipefail

# Informative locally, but required before publishing these crates to crates.io.
conflicts=()
unknown=()

command -v cargo >/dev/null 2>&1 || {
  printf 'ERREUR: cargo est requis pour lire les crates du workspace.\n' >&2
  exit 2
}
command -v python3 >/dev/null 2>&1 || {
  printf 'ERREUR: python3 est requis pour lire les crates du workspace.\n' >&2
  exit 2
}
command -v curl >/dev/null 2>&1 || {
  printf 'ERREUR: curl est requis pour vérifier crates.io.\n' >&2
  exit 2
}

PACKAGE_FILE="$(mktemp)"
trap 'rm -f -- "$PACKAGE_FILE"' EXIT
cargo metadata --no-deps --format-version 1 |
  python3 -c 'import json,sys; print("\n".join(sorted({p["name"] for p in json.load(sys.stdin)["packages"]})))' \
    > "$PACKAGE_FILE"
packages=()
while IFS= read -r package; do
  [[ -n "$package" ]] && packages+=("$package")
done < "$PACKAGE_FILE"
((${#packages[@]} > 0)) || {
  printf 'ERREUR: aucune crate trouvée dans le workspace Cargo.\n' >&2
  exit 2
}

for package in "${packages[@]}"; do
  if status="$(curl --silent --show-error --output /dev/null --write-out '%{http_code}' \
    --connect-timeout 5 --max-time 15 "https://crates.io/api/v1/crates/${package}")"; then
    case "$status" in
      200)
        printf 'CONFLIT: %s existe déjà sur crates.io\n' "$package"
        conflicts+=("$package")
        ;;
      404)
        printf 'LIBRE:    %s non trouvé sur crates.io\n' "$package"
        ;;
      *)
        printf 'INCONNU:  %s (HTTP %s)\n' "$package" "${status:-aucune réponse}"
        unknown+=("$package")
        ;;
    esac
  else
    printf 'INCONNU:  %s (échec de la requête crates.io)\n' "$package"
    unknown+=("$package")
  fi
done

if ((${#conflicts[@]} > 0)); then
  printf '\nConflit(s): %s\n' "${conflicts[*]}"
  echo "Évalue un nom alternatif avant publication ; ne renomme aucun crate silencieusement."
  exit 1
fi
if ((${#unknown[@]} > 0)); then
  printf '\nVérification incomplète pour: %s\n' "${unknown[*]}"
  exit 2
fi
printf "\nAucun nom interrogé n'est actuellement enregistré sur crates.io.\n"
