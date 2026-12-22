#!/usr/bin/env bash
set -Eeuo pipefail

HOME_DIR="${HOME:?HOME doit être défini}"
INSTALL_DIR="$HOME_DIR/.local/bin"
YES=false
DRY_RUN=false
KEEP_CREDENTIALS=false

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'USAGE'
Usage: scripts/uninstall.sh [--yes] [--dry-run] [--keep-credentials]

Désinstalle Nemo pour l'utilisateur courant sur Linux et macOS.
Supprime le binaire, la configuration, les logs hors vault, le cache Nemo
(notamment les sources/modèles whisper.cpp installés dans le cache par Nemo)
et les ajouts Nemo aux fichiers de démarrage du shell.

Les clés fournisseurs que Nemo a rangées dans le trousseau système sont
retirées d'abord : si ce nettoyage échoue, rien n'est supprimé.

Le vault par défaut et tous les vaults personnalisés sont toujours préservés.
Les outils système partagés (FFmpeg, Tesseract, Poppler, Typst, Ollama, etc.)
ne sont jamais désinstallés.

Options:
  --dry-run           Affiche les éléments ciblés et les clés du trousseau
                      sans rien supprimer.
  --keep-credentials  Laisse les clés fournisseurs dans le trousseau et les liste.
  --yes               Confirme sans demander d'interaction.
  -h, --help          Affiche cette aide.
USAGE
}

while (($#)); do
  case "$1" in
    --dry-run) DRY_RUN=true ;;
    --keep-credentials) KEEP_CREDENTIALS=true ;;
    --yes|-y) YES=true ;;
    -h|--help) usage; exit 0 ;;
    *) fail "option inconnue : $1" ;;
  esac
  shift
done

OS="$(uname -s)"
case "$OS" in
  Linux)
    CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME_DIR/.config}/nemo"
    DATA_DIR="${XDG_DATA_HOME:-$HOME_DIR/.local/share}/nemo"
    DEFAULTS_DIR="$DATA_DIR"
    CACHE_DIR="${XDG_CACHE_HOME:-$HOME_DIR/.cache}/nemo"
    WHISPER_CACHE_DIR="$CACHE_DIR"
    SHARED_CONFIG_DATA=false
    ;;
  Darwin)
    PROJECT_DIR="$HOME_DIR/Library/Application Support/org.Nemo.Nemo"
    # Le binaire honore XDG_* (absolus) sur toutes les plateformes ; defaults.json reste
    # lu dans le dossier de l'application.
    CONFIG_DIR="$PROJECT_DIR"
    [[ "${XDG_CONFIG_HOME:-}" == /* ]] && CONFIG_DIR="$XDG_CONFIG_HOME/nemo"
    DATA_DIR="$PROJECT_DIR"
    [[ "${XDG_DATA_HOME:-}" == /* ]] && DATA_DIR="$XDG_DATA_HOME/nemo"
    DEFAULTS_DIR="$PROJECT_DIR"
    CACHE_DIR="$HOME_DIR/Library/Caches/org.Nemo.Nemo"
    [[ "${XDG_CACHE_HOME:-}" == /* ]] && CACHE_DIR="$XDG_CACHE_HOME/nemo"
    # install-whisper.cpp.sh historically used the XDG/default cache on macOS,
    # not ProjectDirs::cache_dir(); remove that Nemo-owned source tree too.
    WHISPER_CACHE_DIR="${XDG_CACHE_HOME:-$HOME_DIR/.cache}/nemo"
    # Le dossier de l'application peut contenir le vault par défaut : jamais supprimé
    # en bloc, seuls ses fichiers de configuration le sont.
    SHARED_CONFIG_DATA=false
    [[ "$CONFIG_DIR" == "$PROJECT_DIR" ]] && SHARED_CONFIG_DATA=true
    ;;
  *)
    fail "plateforme non prise en charge par uninstall.sh : $OS (Windows : utiliser uninstall.ps1)"
    ;;
esac

# Refuse managed roots that are symlinks; never let an uninstall follow an
# application-directory link into an unrelated user directory.
for path in "$CONFIG_DIR" "$DATA_DIR" "$DEFAULTS_DIR" "$CACHE_DIR" "$WHISPER_CACHE_DIR" "$INSTALL_DIR"; do
  [[ ! -L "$path" ]] || fail "répertoire géré symbolique refusé : $path"
done
if [[ "$SHARED_CONFIG_DATA" == true && -L "$CONFIG_DIR/pdf" ]]; then
  fail "répertoire de thèmes PDF symbolique refusé : $CONFIG_DIR/pdf"
fi

MANAGED_FILES=(
  "$DEFAULTS_DIR/defaults.json"
)
MANAGED_TREES=(
  "$DATA_DIR/logs"
  # Licences des polices copiées par l'installateur, à côté de defaults.json.
  "$DEFAULTS_DIR/font-licenses"
  # Ressources installées par `nemo deps` et modèles ASR.
  "$DATA_DIR/resources"
  # Emplacements des versions antérieures (runtime privé du worker, scripts).
  "$DATA_DIR/runtime"
  "$DATA_DIR/dependency-scripts"
  "$CACHE_DIR"
)
if [[ "$WHISPER_CACHE_DIR" != "$CACHE_DIR" ]]; then
  MANAGED_TREES+=("$WHISPER_CACHE_DIR")
fi
# Données IA de Nemo (registre fournisseurs en mode partagé, usage, état
# d'exécution). Un vault a lui aussi un dossier ai/ : celui d'un dossier qui est
# lui-même un vault n'est jamais touché.
PRESERVED_AI_TREES=()
add_ai_tree() {
  local tree="$1/ai" known
  # Configuration et données partagent souvent le même dossier : une fois suffit.
  for known in "${MANAGED_TREES[@]}" ${PRESERVED_AI_TREES[@]+"${PRESERVED_AI_TREES[@]}"}; do
    if [[ "$known" == "$tree" ]]; then return 0; fi
  done
  if [[ -e "$1/nemo-vault.toml" ]]; then
    PRESERVED_AI_TREES+=("$tree")
  else
    MANAGED_TREES+=("$tree")
  fi
}
add_ai_tree "$DATA_DIR"
if [[ "$SHARED_CONFIG_DATA" == true ]]; then
  # Le dossier de l'application garde aussi les données et le vault par défaut :
  # seuls les fichiers de configuration que Nemo y écrit sont retirés.
  MANAGED_FILES+=(
    "$CONFIG_DIR/providers.toml"
    "$CONFIG_DIR/defaults.toml"
    "$CONFIG_DIR/.asr-config-migration.lock"
    "$CONFIG_DIR/audio-profile-migrated"
  )
  # Parcours de bienvenue : onboarding.toml, son verrou onboarding.lock, les
  # copies onboarding.toml.illisible-* et les restes d'écriture atomique
  # .onboarding.toml.<pid>.<uuid>.partial (fichier caché, que le motif
  # onboarding.toml* ne couvre pas).
  for onboarding in "$CONFIG_DIR"/onboarding.toml* "$CONFIG_DIR"/.onboarding.toml.*.partial "$CONFIG_DIR/onboarding.lock"; do
    if [[ -e "$onboarding" || -L "$onboarding" ]]; then MANAGED_FILES+=("$onboarding"); fi
  done
  for backup in "$CONFIG_DIR"/defaults.toml.*.bak; do
    if [[ -e "$backup" || -L "$backup" ]]; then MANAGED_FILES+=("$backup"); fi
  done
  MANAGED_TREES+=("$CONFIG_DIR/pdf/themes" "$CONFIG_DIR/transcribe-sets")
  add_ai_tree "$CONFIG_DIR"
else
  MANAGED_TREES+=("$CONFIG_DIR")
fi
MANAGED_FILES+=("$INSTALL_DIR/nemo" "$INSTALL_DIR/whisper-cli")

# Fichiers qui nomment des clés du trousseau : le registre fournisseurs, son
# ancien emplacement et les liaisons des clés, qui gardent aussi celles des
# profils et connexions supprimés.
NEMO_BINARY="$INSTALL_DIR/nemo"
KEY_RECORDS=(
  "$CONFIG_DIR/ai/providers.toml"
  "$CONFIG_DIR/ai/credential-bindings.toml"
  "$CONFIG_DIR/providers.toml"
)
HAS_KEY_RECORDS=false
for path in "${KEY_RECORDS[@]}"; do
  [[ ! -L "$path" ]] || fail "registre fournisseurs symbolique refusé : $path"
  if [[ -e "$path" ]]; then HAS_KEY_RECORDS=true; fi
done

nemo_binary_usable() {
  [[ -f "$NEMO_BINARY" && -x "$NEMO_BINARY" && ! -L "$NEMO_BINARY" ]]
}

# Liste les clés de Nemo dans le trousseau, sans rien retirer. Le binaire ne lit
# jamais l'entrée standard : sous `curl … | bash`, c'est le script lui-même.
KEYS_LISTED=false
show_stored_keys() {
  if NEMO_NO_UPDATE_CHECK=1 NEMO_NO_ONBOARDING=1 "$NEMO_BINARY" --no-interactive config providers remove-all-credentials --dry-run --list-only </dev/null; then
    KEYS_LISTED=true
  else
    printf 'ATTENTION: les clés du trousseau n\x27ont pas pu être listées.\n' >&2
  fi
}

print_plan() {
  local path
  printf 'Désinstallation Nemo (%s)\n' "$OS"
  for path in "${MANAGED_FILES[@]}"; do printf '  SUPPRIMER fichier : %s\n' "$path"; done
  for path in "${MANAGED_TREES[@]}"; do printf '  SUPPRIMER dossier : %s\n' "$path"; done
  printf '  NETTOYER les blocs PATH Nemo dans les profils Bash/Zsh et la configuration Fish\n'
  if [[ "$HAS_KEY_RECORDS" == true && "$KEEP_CREDENTIALS" == true ]]; then
    printf '  CONSERVER les clés fournisseurs Nemo du trousseau système (--keep-credentials)\n'
  elif [[ "$HAS_KEY_RECORDS" == true ]]; then
    printf '  RETIRER les clés fournisseurs Nemo du trousseau système\n'
  fi
  if [[ -d "$DATA_DIR/vault" ]]; then
    printf '  PRÉSERVER vault : %s\n' "$DATA_DIR/vault"
  fi
  # Forme sûre sous `set -u` avec le Bash 3.2 de macOS, même si la liste est vide.
  for path in ${PRESERVED_AI_TREES[@]+"${PRESERVED_AI_TREES[@]}"}; do
    printf '  PRÉSERVER %s : son dossier parent est un vault\n' "$path"
  done
  printf '  PRÉSERVER tous les autres vaults et les outils système partagés\n'
}

print_plan
if [[ "$HAS_KEY_RECORDS" == true ]]; then
  if nemo_binary_usable; then
    printf '\n'
    show_stored_keys
  elif [[ "$KEEP_CREDENTIALS" == true ]]; then
    printf '\nATTENTION: binaire Nemo absent : les clés que Nemo a pu ranger dans le trousseau (service « nemo ») ne peuvent pas être listées.\n' >&2
  elif [[ "$DRY_RUN" == true ]]; then
    printf '\nATTENTION: le registre fournisseurs existe mais le binaire Nemo manque : la désinstallation s\x27arrêtera avant de supprimer quoi que ce soit. Réinstalle Nemo, ou passe --keep-credentials pour laisser les clés dans le trousseau.\n' >&2
  else
    # Sans le binaire, personne ne pourrait plus retirer ces clés : rien n'est supprimé.
    fail "le registre fournisseurs existe mais le binaire Nemo manque ou n'est pas régulier ; réinstalle Nemo puis relance la désinstallation, ou passe --keep-credentials pour laisser les clés dans le trousseau"
  fi
fi
if [[ "$DRY_RUN" == true ]]; then
  printf '\nPrévisualisation uniquement : aucune modification effectuée.\n'
  exit 0
fi

if [[ "$YES" != true ]]; then
  # Lancé par `curl … | bash`, l'entrée standard est le script lui-même : la réponse
  # est alors lue sur le terminal de contrôle s'il existe.
  if [[ -t 0 ]]; then
    ANSWER_SOURCE=/dev/stdin
  elif { : < /dev/tty; } 2>/dev/null; then
    ANSWER_SOURCE=/dev/tty
  else
    fail "confirmation requise en mode non interactif ; utilise --yes ou --dry-run"
  fi
  printf '\nCette opération supprime la configuration et le cache Nemo, mais conserve les vaults. Continuer ? [y/N] '
  read -r answer < "$ANSWER_SOURCE"
  [[ "$answer" == "y" || "$answer" == "Y" || "$answer" == "yes" || "$answer" == "YES" ]] \
    || { printf 'Désinstallation annulée.\n'; exit 0; }
fi

remove_file() {
  local path="$1"
  if [[ -L "$path" ]]; then
    printf 'ATTENTION: lien symbolique ignoré : %s\n' "$path" >&2
  elif [[ -f "$path" ]]; then
    rm -f -- "$path"
    printf 'Supprimé : %s\n' "$path"
  fi
}

remove_tree() {
  local path="$1"
  if [[ -L "$path" ]]; then
    printf 'ATTENTION: dossier symbolique ignoré : %s\n' "$path" >&2
  elif [[ -d "$path" ]]; then
    rm -rf -- "$path"
    printf 'Supprimé : %s\n' "$path"
  elif [[ -e "$path" ]]; then
    printf 'ATTENTION: chemin non-dossier ignoré : %s\n' "$path" >&2
  fi
}

remove_empty_directory() {
  local path="$1"
  if [[ -d "$path" && ! -L "$path" ]]; then
    rmdir "$path" 2>/dev/null || true
  fi
}

strip_posix_path_block() {
  local target="$1" temporary mode
  [[ -e "$target" ]] || return 0
  if [[ -L "$target" || ! -f "$target" ]]; then
    printf 'ATTENTION: fichier shell non régulier ignoré : %s\n' "$target" >&2
    return 0
  fi
  grep -Fq '# Added by Nemo installer: user-local command directory.' "$target" || return 0
  temporary="$(mktemp "$(dirname -- "$target")/.nemo-uninstall.XXXXXX")"
  if stat -c '%a' "$target" >/dev/null 2>&1; then
    mode="$(stat -c '%a' "$target")"
  else
    mode="$(stat -f '%Lp' "$target")"
  fi
  chmod "$mode" "$temporary"
  awk '
    { lines[NR] = $0 }
    END {
      for (i = 1; i <= NR;) {
        if (i + 5 <= NR &&
            lines[i] == "# Added by Nemo installer: user-local command directory." &&
            lines[i + 1] == "case \":$PATH:\" in" &&
            lines[i + 2] == "  *\":$HOME/.local/bin:\"*) ;;" &&
            lines[i + 3] == "  *) PATH=\"$HOME/.local/bin:$PATH\" ;;" &&
            lines[i + 4] == "esac" &&
            lines[i + 5] == "export PATH") {
          i += 6
        } else {
          print lines[i]
          i++
        }
      }
    }
  ' "$target" > "$temporary"
  if cmp -s "$target" "$temporary"; then
    rm -f -- "$temporary"
  else
    mv -f -- "$temporary" "$target"
    printf 'Bloc PATH Nemo retiré : %s\n' "$target"
  fi
}

strip_fish_path_block() {
  local target="$1" temporary
  [[ -e "$target" ]] || return 0
  if [[ -L "$target" || ! -f "$target" ]]; then
    printf 'ATTENTION: fichier Fish non régulier ignoré : %s\n' "$target" >&2
    return 0
  fi
  if [[ "$(cat "$target")" == 'fish_add_path "$HOME/.local/bin"' ]]; then
    rm -f -- "$target"
    printf 'Configuration PATH Fish retirée : %s\n' "$target"
    return 0
  fi
  grep -Fq '# Added by Nemo installer: user-local command directory.' "$target" || return 0
  temporary="$(mktemp "$(dirname -- "$target")/.nemo-uninstall.XXXXXX")"
  awk '
    { lines[NR] = $0 }
    END {
      for (i = 1; i <= NR;) {
        if (i + 1 <= NR &&
            lines[i] == "# Added by Nemo installer: user-local command directory." &&
            lines[i + 1] == "fish_add_path \"$HOME/.local/bin\"") {
          i += 2
        } else {
          print lines[i]
          i++
        }
      }
    }
  ' "$target" > "$temporary"
  if cmp -s "$target" "$temporary"; then
    rm -f -- "$temporary"
  else
    mv -f -- "$temporary" "$target"
    printf 'Bloc PATH Fish retiré : %s\n' "$target"
  fi
}

# Retire les clés avant leurs registres. Échec fermé : supprimer les registres
# puis le binaire laisserait dans le trousseau des clés que plus rien ne nomme.
if [[ "$HAS_KEY_RECORDS" == true && "$KEEP_CREDENTIALS" != true ]]; then
  NEMO_NO_UPDATE_CHECK=1 NEMO_NO_ONBOARDING=1 "$NEMO_BINARY" --yes --no-interactive config providers remove-all-credentials </dev/null \
    || fail "des clés n'ont pas pu être retirées du trousseau ; aucune donnée Nemo n'a été supprimée. Relance quand le trousseau répond (déverrouillé), ou passe --keep-credentials pour les y laisser"
fi

for path in "${MANAGED_FILES[@]}"; do remove_file "$path"; done
for path in "${MANAGED_TREES[@]}"; do remove_tree "$path"; done

for path in \
  "$HOME_DIR/.profile" "$HOME_DIR/.bashrc" "$HOME_DIR/.bash_profile" \
  "$HOME_DIR/.zprofile" "$HOME_DIR/.zshrc"; do
  strip_posix_path_block "$path"
done
FISH_CONF_D="$HOME_DIR/.config/fish/conf.d"
FISH_DIR="$HOME_DIR/.config/fish"
if [[ -L "$FISH_DIR" || -L "$FISH_CONF_D" ]]; then
  printf 'ATTENTION: configuration Fish symbolique ignorée.\n' >&2
else
  strip_fish_path_block "$FISH_CONF_D/nemo-path.fish"
  remove_empty_directory "$FISH_CONF_D"
  remove_empty_directory "$FISH_DIR"
fi

# Remove only empty Nemo-owned parent directories. The data directory is never recursively removed.
if [[ "$SHARED_CONFIG_DATA" == true ]]; then
  remove_empty_directory "$CONFIG_DIR/pdf"
  remove_empty_directory "$CONFIG_DIR"
else
  remove_empty_directory "$DATA_DIR"
fi
if [[ "$DEFAULTS_DIR" != "$DATA_DIR" && "$DEFAULTS_DIR" != "$CONFIG_DIR" ]]; then
  remove_empty_directory "$DEFAULTS_DIR"
fi
remove_empty_directory "$INSTALL_DIR"
printf '\nDésinstallation terminée. Les vaults Nemo ont été conservés.\n'
if [[ "$HAS_KEY_RECORDS" == true && "$KEEP_CREDENTIALS" == true ]]; then
  LISTED_NOTE=""
  [[ "$KEYS_LISTED" == true ]] && LISTED_NOTE=", listées plus haut"
  printf 'Les clés fournisseurs restent dans le trousseau système (service « nemo »)%s. Nemo désinstallé ne les retire plus : supprime-les avec le gestionnaire de trousseau, ou réinstalle Nemo et lance `nemo --yes config providers remove-all-credentials`.\n' "$LISTED_NOTE"
fi
