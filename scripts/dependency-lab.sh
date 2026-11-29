#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
LAB_DIR="$ROOT_DIR/docker/dependency-lab"
COMPOSE_FILE="$LAB_DIR/compose.yaml"
LOCAL_BUNDLE="${NEMO_LAB_LOCAL_BUNDLE:-$ROOT_DIR/target/dependency-lab/local-build/nemo-local-linux-x86_64.tar.gz}"
LOCAL_CHECKSUM="$LOCAL_BUNDLE.sha256"
LOCAL_CONTAINER_PREFIX="nemo-dependency-lab-local"

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Usage: scripts/dependency-lab.sh COMMAND [DISTRO ...] [-- COMMAND...]

Laboratoire Docker Compose pour tester Nemo sur Ubuntu, Fedora et Arch.

Modes de test :
  fresh DISTRO [-- CMD]   Installation publique dans un conteneur jetable sans Nemo
  start [DISTRO...]       Conteneurs persistants pour les tests successifs
  local                   Compile Nemo une fois depuis le dépôt, puis démarre les trois
                          conteneurs jetables préinstallés avec ce build local

Commandes générales :
  build [DISTRO...]       Construit les images du laboratoire
  rebuild [DISTRO...]     Reconstruit sans cache et récupère les images de base récentes
  fresh DISTRO [-- CMD]   Lance un conteneur jetable, supprimé à la sortie
  start [DISTRO...]       Démarre des conteneurs persistants (tous par défaut)
  shell DISTRO            Ouvre un shell dans un conteneur persistant
  reset DISTRO            Recrée le conteneur persistant puis ouvre un shell
  status                  Affiche l'état des conteneurs persistants
  stop                    Arrête et supprime les conteneurs persistants
  clean                   Supprime conteneurs persistants, réseau et images locales

Mode de test du build local :
  local-build             Compile Nemo une seule fois (builder Ubuntu 24.04) et crée un bundle
  local-start [DISTRO...] Crée des conteneurs jetables avec le bundle local préinstallé
  local-shell DISTRO      Ouvre un terminal dans un conteneur de build local
  local-status            Affiche les conteneurs locaux et l'artifact compilé
  local-stop              Supprime les conteneurs du mode local
  local-clean             Supprime les conteneurs et l'artifact local (pas les caches Cargo)

Distributions : ubuntu (24.04), fedora (latest), arch (latest).

Exemples :
  ./scripts/dependency-lab.sh fresh ubuntu
  ./scripts/dependency-lab.sh start ubuntu fedora arch
  ./scripts/dependency-lab.sh shell ubuntu
  ./scripts/dependency-lab.sh local-build
  ./scripts/dependency-lab.sh local-start ubuntu fedora arch
  ./scripts/dependency-lab.sh local-shell ubuntu
  ./scripts/dependency-lab.sh local
  ./scripts/dependency-lab.sh local-stop

Le mode local compile une seule fois depuis les sources présentes sur l'hôte,
via un builder Docker Ubuntu 24.04 (ABI Linux de référence), puis installe le
même bundle dans des conteneurs neufs. Il ne télécharge aucune release GitHub.
Les conteneurs locaux sont distincts des conteneurs persistants et sont supprimés
par local-stop. Le bundle reste dans target/ pour pouvoir relancer les tests
sans recompiler.

Dans les conteneurs, l'utilisateur est nemo-test et son mot de passe sudo
(de laboratoire uniquement) est : nemo-test.
USAGE
}

compose() {
  docker compose --project-directory "$LAB_DIR" -f "$COMPOSE_FILE" "$@"
}

is_distro() {
  case "${1:-}" in
    ubuntu|fedora|arch) return 0 ;;
    *) return 1 ;;
  esac
}

select_distros() {
  local arg
  SELECTED=()
  if (($# == 0)); then
    SELECTED=(ubuntu fedora arch)
    return 0
  fi
  for arg in "$@"; do
    is_distro "$arg" || fail "distribution inconnue : $arg (ubuntu, fedora ou arch)"
    SELECTED+=("$arg")
  done
}

need_distro() {
  (($# >= 1)) || fail 'distribution manquante (ubuntu, fedora ou arch)'
  is_distro "$1" || fail "distribution inconnue : $1 (ubuntu, fedora ou arch)"
}

local_container_name() {
  printf '%s-%s' "$LOCAL_CONTAINER_PREFIX" "$1"
}

local_image_name() {
  case "$1" in
    ubuntu) printf 'local/nemo-dependency-lab:ubuntu-24.04' ;;
    fedora) printf 'local/nemo-dependency-lab:fedora-latest' ;;
    arch) printf 'local/nemo-dependency-lab:arch-latest' ;;
    *) return 1 ;;
  esac
}

require_running_local_container() {
  local distro="$1"
  local name
  name="$(local_container_name "$distro")"
  [[ "$(docker inspect --format '{{.State.Running}}' "$name" 2>/dev/null || true)" == true ]] \
    || fail "conteneur local $distro absent ou arrêté ; exécute : ./scripts/dependency-lab.sh local-start $distro"
}

verify_local_bundle_checksum() {
  local directory checksum_name
  directory="$(dirname -- "$LOCAL_BUNDLE")"
  checksum_name="$(basename -- "$LOCAL_CHECKSUM")"
  if command -v sha256sum >/dev/null 2>&1; then
    (cd "$directory" && sha256sum --check "$checksum_name")
  elif command -v shasum >/dev/null 2>&1; then
    (cd "$directory" && shasum -a 256 -c "$checksum_name")
  else
    fail 'sha256sum ou shasum est requis pour vérifier le bundle local'
  fi
}

start_local_containers() {
  local distro name image
  local started=()

  [[ -f "$LOCAL_BUNDLE" ]] || fail "bundle local absent : $LOCAL_BUNDLE ; exécute d'abord local-build"
  [[ -f "$LOCAL_CHECKSUM" ]] || fail "somme SHA-256 du bundle absente : $LOCAL_CHECKSUM"
  verify_local_bundle_checksum \
    || fail 'la somme SHA-256 du bundle local est invalide'

  compose build "${SELECTED[@]}"

  for distro in "${SELECTED[@]}"; do
    name="$(local_container_name "$distro")"
    image="$(local_image_name "$distro")"

    # Chaque démarrage local repart d'un système neuf. Les conteneurs locaux
    # sont séparés des services persistants Compose.
    docker rm --force "$name" >/dev/null 2>&1 || true
    printf '\n==> Démarrage du build local sur %s\n' "$distro"
    docker run --detach --rm \
      --name "$name" \
      --hostname "nemo-local-$distro" \
      --env TERM=xterm-256color \
      --entrypoint bash \
      "$image" -lc 'while :; do sleep 3600; done' >/dev/null
    started+=("$name")

    if ! docker cp "$LOCAL_BUNDLE" "$name:/tmp/nemo-local-bundle.tar.gz"; then
      docker rm --force "$name" >/dev/null 2>&1 || true
      fail "impossible de transférer le build local vers $distro"
    fi
    if ! docker exec "$name" nemo-lab-install-local /tmp/nemo-local-bundle.tar.gz; then
      docker rm --force "$name" >/dev/null 2>&1 || true
      fail "installation du build local échouée sur $distro"
    fi
    docker exec --user 0 "$name" rm -f /tmp/nemo-local-bundle.tar.gz >/dev/null
    printf 'Terminal disponible : ./scripts/dependency-lab.sh local-shell %s\n' "$distro"
  done

  printf '\nBuild local installé dans : %s\n' "${SELECTED[*]}"
  printf 'Les conteneurs sont neufs et jetables ; local-stop les supprime.\n'
}

(($# > 0)) || { usage; exit 0; }
ACTION="$1"
shift

if [[ "$ACTION" == help || "$ACTION" == -h || "$ACTION" == --help ]]; then
  usage
  exit 0
fi

command -v docker >/dev/null 2>&1 || fail 'Docker est introuvable. Installe Docker Engine ou Docker Desktop.'
docker compose version >/dev/null 2>&1 || fail 'Docker Compose v2 est requis (commande : docker compose).'
[[ -f "$COMPOSE_FILE" ]] || fail "fichier Compose introuvable : $COMPOSE_FILE"

case "$ACTION" in
  build)
    select_distros "$@"
    compose build "${SELECTED[@]}"
    ;;
  rebuild)
    select_distros "$@"
    compose build --pull --no-cache "${SELECTED[@]}"
    ;;
  fresh)
    need_distro "${1:-}"
    DISTRO="$1"
    shift
    if [[ "${1:-}" == -- ]]; then shift; fi
    if (($# == 0)); then set -- bash -l; fi
    printf 'Conteneur jetable %s : il sera supprimé à la sortie.\n' "$DISTRO"
    printf 'Mot de passe sudo dans le conteneur : nemo-test\n\n'
    compose run --rm --build --no-deps -it "$DISTRO" "$@"
    ;;
  start)
    select_distros "$@"
    compose up -d --build "${SELECTED[@]}"
    compose ps
    ;;
  shell)
    need_distro "${1:-}"
    DISTRO="$1"
    compose up -d --build "$DISTRO"
    printf 'Ouverture du shell %s (sudo password: nemo-test).\n' "$DISTRO"
    compose exec -it "$DISTRO" bash -l
    ;;
  reset)
    need_distro "${1:-}"
    DISTRO="$1"
    compose rm --stop --force "$DISTRO" >/dev/null 2>&1 || true
    compose build --pull --no-cache "$DISTRO"
    compose up -d "$DISTRO"
    printf 'Environnement %s recréé. Mot de passe sudo : nemo-test\n' "$DISTRO"
    compose exec -it "$DISTRO" bash -l
    ;;
  status)
    compose ps -a
    ;;
  stop)
    compose down --remove-orphans
    ;;
  clean)
    compose down --remove-orphans --rmi local --volumes
    ;;
  local-build)
    (($# == 0)) || fail 'local-build n’accepte aucun argument'
    "$ROOT_DIR/scripts/dependency-lab-build-local.sh"
    ;;
  local-start)
    select_distros "$@"
    start_local_containers
    ;;
  local-shell)
    need_distro "${1:-}"
    DISTRO="$1"
    require_running_local_container "$DISTRO"
    printf 'Ouverture du build local %s (sudo password: nemo-test).\n' "$DISTRO"
    docker exec --interactive --tty "$(local_container_name "$DISTRO")" bash -l
    ;;
  local-status)
    printf 'Bundle local : %s\n' "$LOCAL_BUNDLE"
    if [[ -f "$LOCAL_BUNDLE" ]]; then
      if [[ -f "$LOCAL_CHECKSUM" ]]; then
        verify_local_bundle_checksum || true
      fi
    else
      printf 'Aucun build local préparé. Exécute local-build.\n'
    fi
    docker ps --all --filter "name=^${LOCAL_CONTAINER_PREFIX}-" \
      --format 'table {{.Names}}\t{{.Status}}\t{{.Image}}'
    ;;
  local-stop)
    for distro in ubuntu fedora arch; do
      name="$(local_container_name "$distro")"
      docker rm --force "$name" >/dev/null 2>&1 || true
    done
    printf 'Tous les conteneurs du mode local ont été supprimés. Le bundle est conservé.\n'
    ;;
  local-clean)
    for distro in ubuntu fedora arch; do
      name="$(local_container_name "$distro")"
      docker rm --force "$name" >/dev/null 2>&1 || true
    done
    rm -rf -- "$ROOT_DIR/target/dependency-lab/local-build"
    printf 'Conteneurs et artifact local supprimés. Les caches Docker/Cargo sont conservés.\n'
    ;;
  local)
    (($# == 0)) || fail 'local n’accepte aucun argument ; utilise local-start pour sélectionner des distributions'
    "$ROOT_DIR/scripts/dependency-lab-build-local.sh"
    SELECTED=(ubuntu fedora arch)
    start_local_containers
    ;;
  *)
    usage >&2
    fail "commande inconnue : $ACTION"
    ;;
esac
