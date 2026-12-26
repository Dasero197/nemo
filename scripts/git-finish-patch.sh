#!/usr/bin/env bash
set -Eeuo pipefail

# Clôture un patch Nemo sans lancer cargo fmt ni rustfmt.
# Les contrôles de code sont délégués à scripts/verify.sh avec NEMO_SKIP_FORMAT=1.
# Le script refuse un index déjà staged, contrôle les chemins avant et après
# staging, et désindexe automatiquement les changements si la clôture échoue.

fail() {
  printf '\nERREUR : %s\n' "$*" >&2
  exit 1
}

if [[ $# -ne 1 ]]; then
  printf 'Usage : %s "feat(scope): description"\n' "$0" >&2
  exit 2
fi

MESSAGE="$1"
if [[ ! "$MESSAGE" =~ ^(feat|fix|refactor|test|docs|build|ci|chore|perf|security)(\([a-z0-9-]+\))?:\ .+ ]]; then
  fail 'Message de commit non conforme. Exemple : feat(domain): add course invariant'
fi

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT_DIR"

command -v git >/dev/null 2>&1 || fail 'git introuvable'
command -v cargo >/dev/null 2>&1 || fail 'cargo introuvable'

TOP_LEVEL_RAW="$(git rev-parse --show-toplevel 2>/dev/null)" || fail 'Dépôt Git introuvable'
TOP_LEVEL="$(cd -- "$TOP_LEVEL_RAW" && pwd -P)"
[[ "$TOP_LEVEL" == "$ROOT_DIR" ]] || fail 'Le script doit être exécuté depuis la racine du dépôt Nemo.'

BRANCH="$(git branch --show-current)"
[[ -n "$BRANCH" ]] || fail 'HEAD détachée : sélectionne une branche de patch avant la clôture.'
case "$BRANCH" in
  patch/*) ;;
  *) fail "La clôture est réservée aux branches patch/* ; branche actuelle : $BRANCH" ;;
esac

# Détecter les opérations Git en cours, y compris rebase et séquenceur.
for marker in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD BISECT_LOG; do
  marker_path="$(git rev-parse --git-path "$marker")"
  [[ ! -e "$marker_path" ]] || fail "Opération Git en cours détectée ($marker). Termine-la ou annule-la avant la clôture."
done
for marker in rebase-merge rebase-apply sequencer; do
  marker_path="$(git rev-parse --git-path "$marker")"
  [[ ! -e "$marker_path" ]] || fail "Opération Git en cours détectée ($marker). Termine-la ou annule-la avant la clôture."
done

# Éviter de mélanger des changements staged avant le lancement du script.
if ! git diff --cached --quiet; then
  printf 'Des changements sont déjà staged :\n' >&2
  git diff --cached --name-status >&2
  fail 'Index Git déjà non vide. Examine ces changements et désindexe-les avant de relancer.'
fi

[[ -n "$(git status --porcelain=v1 --untracked-files=all)" ]] || fail 'Aucun changement à clôturer.'
[[ -t 0 ]] || fail 'Terminal interactif requis : relance ce script depuis ton terminal pour confirmer le commit.'

git var GIT_AUTHOR_IDENT >/dev/null 2>&1 || fail 'Identité Git auteur absente : configure user.name et user.email.'
git var GIT_COMMITTER_IDENT >/dev/null 2>&1 || fail 'Identité Git committer absente : configure user.name et user.email.'

VERIFY_SCRIPT="$ROOT_DIR/scripts/verify.sh"
[[ -x "$VERIFY_SCRIPT" ]] || fail 'scripts/verify.sh absent ou non exécutable.'

is_protected_path() {
  local path="$1"

  # Les exemples de configuration sont versionnables ; les autres .env sont refusés.
  case "$path" in
    .env.example|*/.env.example) ;;
    .env|.env.*|*/.env|*/.env.*|.envrc|*/.envrc|.netrc|*/.netrc|.npmrc|*/.npmrc|.pypirc|*/.pypirc)
      return 0
      ;;
  esac

  # Répertoires de données/runtime qui ne doivent jamais entrer dans un commit.
  case "$path" in
    .nemo|.nemo/*|*/.nemo|*/.nemo/*) return 0 ;;
    materials|materials/*|*/materials|*/materials/*) return 0 ;;
    recordings|recordings/*|*/recordings|*/recordings/*) return 0 ;;
    models|models/*|*/models|*/models/*) return 0 ;;
    .cache|.cache/*|*/.cache|*/.cache/*) return 0 ;;
  esac

  # Bases de données et journaux SQLite associés.
  case "$path" in
    *.sqlite|*.sqlite-*|*.sqlite3|*.sqlite3-*|*.db|*.db-wal|*.db-shm|*.db-journal)
      return 0
      ;;
  esac

  # Clés privées, certificats exportables et identifiants locaux.
  case "$path" in
    *.pem|*.key|*.p12|*.pfx|*.jks|*.keystore|id_rsa|*/id_rsa|id_ed25519|*/id_ed25519|id_ecdsa|*/id_ecdsa|known_hosts|*/known_hosts)
      return 0
      ;;
    credentials.json|*/credentials.json|service-account*.json|*/service-account*.json)
      return 0
      ;;
  esac

  # Un fichier nommé secrets.* est refusé, sauf un module Rust (secrets.rs) :
  # un secrets.sh, secrets.py, secrets.ps1 ou secrets.md peut contenir de vraies clés.
  case "$path" in
    *.rs) ;;
    secrets.*|*/secrets.*) return 0 ;;
  esac

  # Médias sources et fichiers de poids/modèles volumineux.
  case "$path" in
    *.m4a|*.mp3|*.wav|*.flac|*.aac|*.ogg|*.opus|*.aif|*.aiff|*.amr|*.caf|*.wma|*.3gp|*.mp4|*.mov|*.avi|*.mkv|*.webm)
      return 0
      ;;
    *.gguf|*.safetensors|*.onnx|*.pt|*.pth|*.tflite|*.ckpt|*.ggml)
      return 0
      ;;
  esac

  return 1
}

check_changed_paths() {
  local path
  while IFS= read -r -d '' path; do
    [[ -n "$path" ]] || continue

    # Autoriser le retrait d'un fichier protégé déjà présent dans le dépôt.
    # En revanche, bloquer son ajout ou sa modification.
    if [[ -e "$ROOT_DIR/$path" || -L "$ROOT_DIR/$path" ]]; then
      if is_protected_path "$path"; then
        fail "Fichier de données ou potentiellement sensible détecté : $path. Ne le commite pas via ce script."
      fi
    fi
  done
}

collect_worktree_paths() {
  {
    git diff --name-only --no-renames -z HEAD
    git ls-files --others --exclude-standard -z
  } | sort -zu
}

# Première vérification avant les contrôles (pour ne pas lancer une compilation
# si un média, une base locale ou un secret est déjà présent dans le patch).
collect_worktree_paths | check_changed_paths

printf '\nPatch à clôturer : %s\n' "$BRANCH"
printf 'Commit           : %s\n' "$MESSAGE"
printf 'Format Rust      : différé (aucun appel à cargo fmt/rustfmt)\n'
printf '\nLancement des contrôles sans formatage...\n'

NEMO_SKIP_FORMAT=1 "$VERIFY_SCRIPT"

# Revérifier après les tests : ils peuvent créer des fichiers dans le dépôt.
collect_worktree_paths | check_changed_paths
git diff --check

STAGING_STARTED=0
COMMIT_CREATED=0
cleanup_on_exit() {
  local exit_status=$?
  trap - EXIT

  # L'index était vide au démarrage : on peut donc désindexer sans toucher
  # à un staging préexistant si une étape échoue ou si l'utilisateur annule.
  if (( STAGING_STARTED == 1 && COMMIT_CREATED == 0 )); then
    git reset --quiet HEAD -- . || {
      printf '\nATTENTION : impossible de désindexer automatiquement. Vérifie git status.\n' >&2
    }
  fi

  exit "$exit_status"
}
trap cleanup_on_exit EXIT

STAGING_STARTED=1
git add -A -- .

if git diff --cached --quiet; then
  fail 'Aucun changement versionnable après staging.'
fi

# Dernière vérification sur le contenu réellement placé dans l'index.
git diff --cached --name-only --no-renames -z HEAD | check_changed_paths
git diff --cached --check

printf '\nFichiers qui seront inclus dans le commit :\n'
git diff --cached --name-status
printf '\nRésumé :\n'
git diff --cached --stat

read -r -p 'Confirmer ce commit ? [o/N] ' answer
case "$(printf '%s' "$answer" | tr '[:upper:]' '[:lower:]')" in
  o|oui|y|yes) ;;
  *)
    printf '\nCommit annulé. Les modifications du working tree sont conservées et seront désindexées.\n' >&2
    exit 1
    ;;
esac

git commit -m "$MESSAGE"
COMMIT_CREATED=1

printf '\nPatch committé : '
git log -1 --oneline
printf '\nÉtat Git après commit :\n'
git status --short --branch
