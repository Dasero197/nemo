#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_DIR="${HOME:?HOME doit être défini}/.local/bin"
NO_PATH=false
TEMP_FILES=()

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

warn() {
  printf 'ATTENTION: %s\n' "$*" >&2
}

usage() {
  cat <<'EOF'
Usage: scripts/install-from-source.sh [--no-path]

Construit nemo en mode release depuis ce checkout et l'installe dans
~/.local/bin/nemo. Par défaut, ajoute ~/.local/bin au démarrage du shell
utilisateur afin que la commande soit disponible dans les nouveaux terminaux.

Options:
  --no-path  Ne modifie pas les fichiers de démarrage du shell.
  -h, --help Affiche cette aide.
EOF
}

cleanup() {
  local file
  for file in "${TEMP_FILES[@]}"; do
    rm -f -- "$file"
  done
}
trap cleanup EXIT

while (($#)); do
  case "$1" in
    --no-path)
      NO_PATH=true
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "option inconnue : $1"
      ;;
  esac
  shift
done

[[ "$(uname -s)" == "Linux" ]] || fail "cet installateur prend actuellement en charge Linux uniquement"

for command_name in cargo rustc install mktemp cp mv grep dirname mkdir chmod rm cat; do
  command -v "$command_name" >/dev/null 2>&1 || fail "commande requise absente : $command_name"
done

cd "$ROOT_DIR"
[[ -f Cargo.lock ]] || fail "Cargo.lock absent ; exécute d'abord cargo generate-lockfile"

printf 'Compilation de Nemo en mode release depuis %s\n' "$ROOT_DIR"
cargo build --release --locked -p nemo-cli --bin nemo

if [[ -n "${CARGO_TARGET_DIR:-}" ]]; then
  TARGET_DIR="$CARGO_TARGET_DIR"
  [[ "$TARGET_DIR" == /* ]] || TARGET_DIR="$ROOT_DIR/$TARGET_DIR"
else
  TARGET_DIR="$ROOT_DIR/target"
fi
BUILT_BINARY="$TARGET_DIR/release/nemo"
[[ -x "$BUILT_BINARY" ]] || fail "binaire release introuvable ou non exécutable : $BUILT_BINARY"

mkdir -p "$INSTALL_DIR"
INSTALLED_BINARY="$INSTALL_DIR/nemo"
if [[ -L "$INSTALLED_BINARY" ]]; then
  fail "refus de remplacer le lien symbolique d'installation : $INSTALLED_BINARY"
fi
if [[ -e "$INSTALLED_BINARY" && ! -f "$INSTALLED_BINARY" ]]; then
  fail "la destination existe mais n'est pas un fichier régulier : $INSTALLED_BINARY"
fi

INSTALL_TMP="$(mktemp "$INSTALL_DIR/.nemo.XXXXXX")"
TEMP_FILES+=("$INSTALL_TMP")
install -m 0755 "$BUILT_BINARY" "$INSTALL_TMP"
mv -f -- "$INSTALL_TMP" "$INSTALLED_BINARY"

# The runtime reads this file once per process. Keep the installed copy aligned
# with the binary; the embedded copy remains a safe fallback for portable use.
DATA_ROOT="${XDG_DATA_HOME:-${HOME:?HOME doit être défini}/.local/share}"
DEFAULTS_DIR="$DATA_ROOT/nemo"
mkdir -p -- "$DEFAULTS_DIR"
DEFAULTS_TMP="$(mktemp "$DEFAULTS_DIR/.defaults.XXXXXX")"
TEMP_FILES+=("$DEFAULTS_TMP")
install -m 0644 "$ROOT_DIR/config/defaults.json" "$DEFAULTS_TMP"
mv -f -- "$DEFAULTS_TMP" "$DEFAULTS_DIR/defaults.json"

append_path_block() {
  local target="$1"
  local marker="$2"
  local block="$3"
  local parent temporary

  if [[ -L "$target" ]]; then
    warn "fichier de démarrage symbolique ignoré : $target"
    return 1
  fi
  if [[ -e "$target" && ! -f "$target" ]]; then
    warn "fichier de démarrage non régulier ignoré : $target"
    return 1
  fi
  if [[ -f "$target" ]] && grep -Fq "$marker" "$target"; then
    return 0
  fi

  parent="$(dirname -- "$target")"
  mkdir -p "$parent" || {
    warn "impossible de créer le dossier de configuration : $parent"
    return 1
  }
  temporary="$(mktemp "$parent/.nemo-path.XXXXXX")" || {
    warn "impossible de créer un fichier temporaire dans : $parent"
    return 1
  }
  TEMP_FILES+=("$temporary")
  if [[ -f "$target" ]]; then
    cp -p -- "$target" "$temporary" || {
      warn "impossible de préserver le fichier existant : $target"
      return 1
    }
  else
    chmod 0644 "$temporary" || {
      warn "impossible de définir les permissions du fichier : $temporary"
      return 1
    }
  fi
  printf '\n%s\n' "$block" >> "$temporary" || {
    warn "impossible d'écrire le chemin Nemo dans : $temporary"
    return 1
  }
  mv -f -- "$temporary" "$target" || {
    warn "impossible de mettre à jour le fichier de démarrage : $target"
    return 1
  }
}

configure_shell_path() {
  local shell_name="${SHELL:-}"
  local posix_block fish_file fish_block
  shell_name="${shell_name##*/}"
  posix_block=$(cat <<'EOF'
# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
EOF
)
  case "$shell_name" in
    bash)
      if ! append_path_block "$HOME/.profile" "# Added by Nemo installer:" "$posix_block"; then
        warn "impossible de configurer ~/.profile ; ~/.bashrc sera utilisé pour les terminaux Bash"
      fi
      append_path_block "$HOME/.bashrc" "# Added by Nemo installer:" "$posix_block" || return 1
      ;;
    zsh)
      if ! append_path_block "$HOME/.profile" "# Added by Nemo installer:" "$posix_block"; then
        warn "impossible de configurer ~/.profile ; ~/.zshrc sera utilisé pour les terminaux Zsh"
      fi
      append_path_block "$HOME/.zshrc" "# Added by Nemo installer:" "$posix_block" || return 1
      ;;
    fish)
      fish_file="$HOME/.config/fish/conf.d/nemo-path.fish"
      fish_block=$(cat <<'EOF'
# Added by Nemo installer: user-local command directory.
fish_add_path "$HOME/.local/bin"
EOF
)
      append_path_block "$fish_file" "# Added by Nemo installer:" "$fish_block" || return 1
      ;;
    *)
      append_path_block "$HOME/.profile" "# Added by Nemo installer:" "$posix_block" || return 1
      warn "shell non reconnu ($shell_name) ; ajoute $INSTALL_DIR à PATH si ton shell ne lit pas ~/.profile"
      ;;
  esac
}

path_configured=false
if [[ "$NO_PATH" == true ]]; then
  printf 'Configuration automatique de PATH désactivée (--no-path).\n'
else
  case ":${PATH:-}:" in
    *":$INSTALL_DIR:"*)
      path_configured=true
      ;;
    *)
      if configure_shell_path; then
        path_configured=true
      else
        warn "Nemo est installé, mais PATH n'a pas pu être configuré automatiquement."
      fi
      ;;
  esac
fi

printf '\nNemo installé : %s\n' "$INSTALLED_BINARY"
printf 'Defaults installés : %s\n' "$DEFAULTS_DIR/defaults.json"
"$INSTALLED_BINARY" --version
if [[ "$path_configured" == true ]]; then
  printf 'Ouvre un nouveau terminal pour utiliser `nemo` partout.\n'
else
  printf 'Pour ce terminal, exécute : export PATH="%s:$PATH"\n' "$INSTALL_DIR"
fi
printf 'Pour mettre à jour depuis les sources : récupère le code voulu puis relance scripts/install-from-source.sh.\n'
