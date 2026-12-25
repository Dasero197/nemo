#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

section() { printf '\n\033[1;34m==> %s\033[0m\n' "$*"; }
fail() { printf '\nERREUR: %s\n' "$*" >&2; exit 1; }

usage() {
  cat <<'EOF'
Usage: scripts/verify.sh [--help|--list|TASK ...]

Sans tâche, exécute la suite CI locale. Plusieurs tâches peuvent être combinées.

Tâches:
  bootstrap        Vérifie les outils Rust et les prérequis locaux
  contracts        Vérifie les contrats CLI, observabilité, niveaux des crates, écritures atomiques et architecture IA
  ai-architecture  Vérifie l'autonomie architecturale de nemo-ai
  lab              Teste le bundle local et l’orchestration du laboratoire Docker (Docker simulé)
  format           Vérifie rustfmt
  check            cargo check --workspace --all-targets --all-features
  clippy           Exécute Clippy strict
  test             Exécute les tests du workspace
  docs             Construit la documentation Rust sans avertissements
  licenses         Vérifie les licences avec cargo-deny
  advisories       Vérifie les avis de sécurité RustSec avec cargo-deny (Internet requis)
  msrv             Compile le workspace avec la version minimale de Rust déclarée
  crate-names      Vérifie les noms de crates sur crates.io (Internet requis)
  diff             Vérifie les espaces et marqueurs de conflit du diff Git
  rust             Alias pour format, clippy, test et docs
  quality          Alias pour contracts, lab, format, clippy, docs et licenses
  ci               Alias pour quality, test et diff
  all              Alias pour bootstrap et ci

Exemples:
  scripts/verify.sh
  scripts/verify.sh contracts test
  scripts/verify.sh quality
  scripts/verify.sh all
  scripts/verify.sh crate-names  # uniquement avant une publication crates.io
EOF
}

if (($# == 1)); then
  case "$1" in
    -h|--help) usage; exit 0 ;;
    --list)
      printf '%s\n' bootstrap contracts ai-architecture lab format check clippy test docs licenses advisories msrv crate-names diff rust quality ci all
      exit 0
      ;;
  esac
fi

TASKS=()
add_task() {
  local task="$1" existing
  for existing in ${TASKS[@]+"${TASKS[@]}"}; do
    [[ "$existing" == "$task" ]] && return 0
  done
  TASKS+=("$task")
}

add_group() {
  case "$1" in
    bootstrap|ai-architecture|lab|format|check|clippy|test|docs|licenses|advisories|msrv|crate-names|diff)
      add_task "$1"
      ;;
    contracts)
      add_task contracts
      add_task ai-architecture
      ;;
    rust)
      # Clippy compile tout ce que check compile, avec les mêmes options.
      add_task format
      add_task clippy
      add_task test
      add_task docs
      ;;
    quality)
      add_task contracts
      add_task lab
      add_task format
      add_task clippy
      add_task docs
      add_task licenses
      ;;
    ci)
      add_group quality
      add_task test
      add_task diff
      ;;
    all)
      add_task bootstrap
      add_group ci
      ;;
    *)
      fail "tâche inconnue : $1 (utilise --list pour afficher les choix)"
      ;;
  esac
}

if (($# == 0)); then
  add_group ci
else
  for task in "$@"; do
    add_group "$task"
  done
fi

needs_cargo=false
needs_rustfmt=false
needs_clippy=false
for task in ${TASKS[@]+"${TASKS[@]}"}; do
  case "$task" in
    format) needs_cargo=true; needs_rustfmt=true ;;
    ai-architecture|check|test|docs|licenses|advisories|msrv) needs_cargo=true ;;
    clippy) needs_cargo=true; needs_clippy=true ;;
  esac
done

if [[ "$needs_cargo" == true ]]; then
  command -v cargo >/dev/null 2>&1 || fail "cargo introuvable ; installe Rust stable"
  if [[ ! -f Cargo.lock ]]; then
    section "Génération initiale de Cargo.lock"
    cargo generate-lockfile
  fi
fi
if [[ "$needs_rustfmt" == true ]]; then
  command -v rustfmt >/dev/null 2>&1 || fail "rustfmt introuvable ; rustup component add rustfmt"
fi
if [[ "$needs_clippy" == true ]]; then
  cargo clippy --version >/dev/null 2>&1 || fail "Clippy introuvable ; rustup component add clippy"
fi

for task in ${TASKS[@]+"${TASKS[@]}"}; do
  case "$task" in
    bootstrap)
      section "Prérequis locaux"
      ./scripts/bootstrap-check.sh
      ;;
    contracts)
      section "Contrat de sortie CLI"
      ./scripts/check-cli-renderer.sh
      section "Contrat d'observabilité applicative"
      ./scripts/check-observability.sh
      section "Niveaux des crates"
      ./scripts/check-crate-levels.sh
      section "Écritures atomiques"
      ./scripts/check-atomic-writes.sh
      section "Créations privées de fichiers et dossiers"
      ./scripts/check-private-writes.sh
      section "Accès protégés aux originaux"
      ./scripts/check-original-access.sh
      section "Autonomie architecturale de nemo-ai"
      ./scripts/check-nemo-ai-architecture.sh
      section "Isolation du trousseau des tests e2e"
      ./scripts/check-e2e-keyring-isolation.sh
      ./scripts/test-check-e2e-keyring-isolation.sh
      section "Développement local du worker faster-whisper"
      ./scripts/test-worker-source.sh
      ./scripts/test-helper-scripts.sh
      ;;
    ai-architecture)
      section "Autonomie architecturale de nemo-ai"
      ./scripts/check-nemo-ai-architecture.sh
      ;;
    lab)
      section "Laboratoire Docker multi-distribution"
      bash ./scripts/test-dependency-lab.sh
      ;;
    format)
      if [[ "${NEMO_SKIP_FORMAT:-0}" == "1" ]]; then
        section "Format Rust ignoré (NEMO_SKIP_FORMAT=1)"
      else
        section "Format Rust"
        cargo fmt --all -- --check
      fi
      ;;
    check)
      section "Vérification workspace"
      cargo check --workspace --all-targets --all-features
      ;;
    clippy)
      section "Clippy strict"
      cargo clippy --workspace --all-targets --all-features -- -D warnings
      ;;
    test)
      section "Tests workspace"
      # Les tests tournent avec un HOME vide et jetable : aucun ne doit lire ni écrire la
      # configuration, le cache, les données ou les quotas IA réels de l'utilisateur.
      test_home="$(mktemp -d)"
      if ! env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME \
        HOME="$test_home" \
        CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
        RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
        cargo test --workspace --all-features; then
        rm -rf "$test_home"
        fail "tests en échec"
      fi
      # Seul le cache du compilateur C (ccache), utilisé à la compilation, est toléré.
      leaked="$(find "$test_home" -mindepth 1 \
        -not -path "$test_home/.cache" -not -path "$test_home/.cache/ccache*" -print | head -20)"
      rm -rf "$test_home"
      if [[ -n "$leaked" ]]; then
        printf '%s\n' "$leaked" >&2
        fail "des tests ont écrit dans le HOME de l'utilisateur ; isole-les dans un dossier temporaire"
      fi
      ;;
    docs)
      section "Documentation Rust"
      RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
      ;;
    licenses)
      command -v cargo-deny >/dev/null 2>&1 || fail "cargo-deny absent ; installe-le avec cargo install cargo-deny --locked --version 0.22.0"
      section "Licences des dépendances"
      cargo deny check licenses
      ;;
    advisories)
      command -v cargo-deny >/dev/null 2>&1 || fail "cargo-deny absent ; installe-le avec cargo install cargo-deny --locked --version 0.22.0"
      section "Avis de sécurité des dépendances"
      # Une vulnérabilité bloque ; un avis toléré figure dans deny.toml avec sa raison.
      cargo deny check advisories
      ;;
    msrv)
      msrv="$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)"
      [[ -n "$msrv" ]] || fail "rust-version introuvable dans Cargo.toml"
      # rustup distingue le canal « 1.89 » de la version « 1.89.0 » : on vise la
      # première version de la série, celle que la rust-version promet.
      [[ "$msrv" == *.*.* ]] || msrv="$msrv.0"
      rustup run "$msrv" rustc --version >/dev/null 2>&1 \
        || fail "Rust $msrv absent ; installe-le avec rustup toolchain install $msrv --profile minimal"
      section "Version minimale de Rust ($msrv)"
      # Cible séparée : la toolchain épinglée et la MSRV ne partagent pas d'artefacts.
      CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/msrv" cargo "+$msrv" check --workspace --all-targets --locked
      ;;
    crate-names)
      section "Noms de crates sur crates.io"
      ./scripts/check-crate-names.sh
      ;;
    diff)
      section "Vérification diff"
      if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
        git diff --check || fail "git diff --check a échoué"
        # Un fichier source ignoré par Git compile en local mais manque à tout clone
        # (CI, release) : aucune source du workspace ne doit être ignorée.
        ignored_sources="$(git ls-files --others --ignored --exclude-standard -- \
          'crates/**/*.rs' 'crates/**/Cargo.toml' 'crates/**/*.sql' 'crates/**/*.json' \
          'crates/**/*.typ' 'crates/**/*.md' 'Cargo.toml' 'Cargo.lock' 'scripts/*' 'config/*' 'assets/**')"
        [[ -z "$ignored_sources" ]] || fail "sources ignorées par Git (absentes de tout clone) : ${ignored_sources//$'\n'/, }"
      else
        fail "dépôt Git introuvable ; le contrôle du diff ne peut pas être exécuté"
      fi
      ;;
  esac
done

printf '\n\033[1;32mTâches terminées avec succès : %s\033[0m\n' "${TASKS[*]}"
