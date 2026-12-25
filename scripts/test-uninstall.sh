#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
TEMP_DIR="$(mktemp -d)"
trap 'rm -rf -- "$TEMP_DIR"' EXIT

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

case "$(uname -s)" in
  Linux|Darwin) ;;
  *) fail "plateforme de test non prise en charge : $(uname -s)" ;;
esac

# Les deux dispositions (Linux, macOS) sont testées sur tout hôte : un `uname`
# factice choisit la branche du désinstalleur.
fake_uname() {
  mkdir -p "$TEMP_DIR/uname-$1"
  printf '#!/bin/sh\necho %s\n' "$1" > "$TEMP_DIR/uname-$1/uname"
  chmod +x "$TEMP_DIR/uname-$1/uname"
}

# Prépare une installation complète dans un HOME neuf. Les registres de clés
# sont créés par chaque scénario.
new_home() {
  HOME_TEST="$TEMP_DIR/$OS-$1"
  CONFIG_HOME="$HOME_TEST/.config"
  DATA_HOME="$HOME_TEST/.local/share"
  CACHE_HOME="$HOME_TEST/.cache"
  INSTALL_BIN="$HOME_TEST/.local/bin"
  STUB_LOG="$HOME_TEST/nemo-calls.log"
  case "$OS" in
    Linux)
      CONFIG_DIR="$CONFIG_HOME/nemo"
      DATA_DIR="$DATA_HOME/nemo"
      CACHE_DIR="$CACHE_HOME/nemo"
      WHISPER_CACHE_DIR="$CACHE_DIR"
      SHARED_CONFIG_DATA=false
      ;;
    Darwin)
      PROJECT_DIR="$HOME_TEST/Library/Application Support/org.Nemo.Nemo"
      CONFIG_DIR="$PROJECT_DIR"
      DATA_DIR="$PROJECT_DIR"
      CACHE_DIR="$HOME_TEST/Library/Caches/org.Nemo.Nemo"
      WHISPER_CACHE_DIR="$CACHE_HOME/nemo"
      SHARED_CONFIG_DATA=true
      ;;
    *)
      fail "plateforme de test non prise en charge : $OS"
      ;;
  esac

  mkdir -p \
    "$CONFIG_DIR/pdf/themes/custom" \
    "$DATA_DIR/logs" \
    "$DATA_DIR/resources/typst/0.15.1" \
    "$DATA_DIR/runtime/asr/faster-whisper/current" \
    "$DATA_DIR/dependency-scripts" \
    "$DATA_DIR/vault" \
    "$CACHE_DIR/src/whisper.cpp-test" \
    "$WHISPER_CACHE_DIR/src/whisper.cpp-legacy-test" \
    "$DATA_DIR/ai" \
    "$INSTALL_BIN" \
    "$HOME_TEST/.config/fish/conf.d"

  printf '%s\n' 'timezone = "UTC"' > "$CONFIG_DIR/defaults.toml"
  printf '%s\n' '{}' > "$CONFIG_DIR/pdf/themes/custom/theme.json"
  printf '%s\n' '{}' > "$DATA_DIR/defaults.json"
  mkdir -p "$DATA_DIR/font-licenses"
  printf '%s\n' 'licence' > "$DATA_DIR/font-licenses/Inter-LICENSE.txt"
  printf '%s\n' 'log' > "$DATA_DIR/logs/nemo-test.log"
  printf '%s\n' 'usage' > "$DATA_DIR/ai/usage.sqlite3"
  printf '%s\n' 'runtime' > "$DATA_DIR/ai/runtime.sqlite3"
  if [[ "$SHARED_CONFIG_DATA" == true ]]; then
    # Tout ce que Nemo écrit dans le dossier de configuration partagé.
    mkdir -p "$CONFIG_DIR/transcribe-sets"
    printf '%s\n' 'name = "standard"' > "$CONFIG_DIR/transcribe-sets/standard.toml"
    printf '%s\n' 'version = 1' > "$CONFIG_DIR/onboarding.toml"
    : > "$CONFIG_DIR/onboarding.lock"
    printf '%s\n' 'illisible' > "$CONFIG_DIR/onboarding.toml.illisible-20261220T000000Z"
    printf '%s\n' 'reste' > "$CONFIG_DIR/.onboarding.toml.123.abc.partial"
    : > "$CONFIG_DIR/.asr-config-migration.lock"
    : > "$CONFIG_DIR/audio-profile-migrated"
    printf '%s\n' 'timezone = "UTC"' > "$CONFIG_DIR/defaults.toml.pre-asr-v2.bak"
    printf '%s\n' 'timezone = "UTC"' > "$CONFIG_DIR/defaults.toml.20261220T000000Z.bak"
  fi
  printf '%s\n' 'vault data must survive' > "$DATA_DIR/vault/keep.txt"
  printf '%s\n' 'whisper source' > "$CACHE_DIR/src/whisper.cpp-test/README.md"
  printf '%s\n' 'legacy whisper source' > "$WHISPER_CACHE_DIR/src/whisper.cpp-legacy-test/README.md"
  printf '%s\n' '# user profile content' > "$HOME_TEST/.profile"
  cat >> "$HOME_TEST/.profile" <<'PROFILE'

# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
PROFILE
  printf '%s\n' '# custom bash config' > "$HOME_TEST/.bashrc"
  cat >> "$HOME_TEST/.bashrc" <<'PROFILE'

# Added by Nemo installer: user-local command directory.
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) PATH="$HOME/.local/bin:$PATH" ;;
esac
export PATH
PROFILE
  printf '%s\n' 'fish_add_path "$HOME/.local/bin"' > "$HOME_TEST/.config/fish/conf.d/nemo-path.fish"

  # Un binaire factice note chaque appel au lieu de toucher au vrai trousseau du
  # développeur. Il échoue s'il peut lire l'entrée standard : sous `curl … | bash`,
  # ce serait la suite du script.
  cat > "$INSTALL_BIN/nemo" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$NEMO_STUB_LOG"
if IFS= read -r _; then
  printf 'le binaire a lu l entrée standard du désinstalleur\n' >&2
  exit 65
fi
# Le désinstalleur ne doit ni interroger GitHub ni lancer l'accueil.
if [[ "${NEMO_NO_UPDATE_CHECK:-}" != 1 || "${NEMO_NO_ONBOARDING:-}" != 1 ]]; then
  printf 'le binaire est lancé sans NEMO_NO_UPDATE_CHECK=1 NEMO_NO_ONBOARDING=1\n' >&2
  exit 66
fi
case "$*" in
  "--no-interactive config providers remove-all-credentials --dry-run --list-only")
    # Un trousseau qui ne répond pas : l'inventaire échoue sans rien lister.
    if [[ "${NEMO_STUB_LIST_EXIT:-0}" != 0 ]]; then exit "$NEMO_STUB_LIST_EXIT"; fi
    printf 'Clés de Nemo dans le trousseau : provider:stub\n' ;;
  "--no-interactive config providers remove-all-credentials --dry-run")
    # Sans --list-only, l'aperçu renvoie vers une commande Nemo : les désinstalleurs doivent l'éviter.
    printf 'Clés de Nemo dans le trousseau : provider:stub\n`nemo config providers remove-all-credentials --yes` les retirent.\n' ;;
  "--yes --no-interactive config providers remove-all-credentials")
    exit "${NEMO_STUB_PURGE_EXIT:-0}" ;;
  *) exit 64 ;;
esac
STUB
  chmod +x "$INSTALL_BIN/nemo"
  printf '%s\n' 'whisper binary' > "$INSTALL_BIN/whisper-cli"
}

modern_registry() {
  mkdir -p "$CONFIG_DIR/ai"
  printf '%s\n' 'providers = []' > "$CONFIG_DIR/ai/providers.toml"
  printf '%s\n' 'version = 1' > "$CONFIG_DIR/ai/credential-bindings.toml"
}

# L'entrée standard simule `curl … | bash` : la suite du script attend derrière.
run_uninstaller() {
  if [[ "$OS" == Darwin ]]; then
    # Disposition macOS par défaut (Library/…) : sans XDG_*, que Nemo et le
    # désinstalleur honorent aussi sur macOS quand elles sont définies.
    env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME \
      HOME="$HOME_TEST" NEMO_STUB_LOG="$STUB_LOG" PATH="$TEMP_DIR/uname-$OS:$PATH" \
      bash "$ROOT_DIR/scripts/uninstall.sh" "$@" <<<'echo suite du script'
  else
    env \
      HOME="$HOME_TEST" NEMO_STUB_LOG="$STUB_LOG" PATH="$TEMP_DIR/uname-$OS:$PATH" \
      XDG_CONFIG_HOME="$CONFIG_HOME" \
      XDG_DATA_HOME="$DATA_HOME" \
      XDG_CACHE_HOME="$CACHE_HOME" \
      bash "$ROOT_DIR/scripts/uninstall.sh" "$@" <<<'echo suite du script'
  fi
}

calls() {
  if [[ -f "$STUB_LOG" ]]; then cat "$STUB_LOG"; fi
}

purge_was_called() {
  grep -Fxq -- '--yes --no-interactive config providers remove-all-credentials' "$STUB_LOG" 2>/dev/null
}

assert_untouched() {
  local scenario="$1"
  [[ -e "$CONFIG_DIR/defaults.toml" ]] || fail "$scenario : la configuration a été supprimée"
  [[ -f "$DATA_DIR/vault/keep.txt" ]] || fail "$scenario : le vault a été touché"
  [[ -d "$CACHE_DIR" ]] || fail "$scenario : le cache a été supprimé"
}

assert_uninstalled() {
  local scenario="$1" removed
  for removed in \
    "$INSTALL_BIN/nemo" \
    "$INSTALL_BIN/whisper-cli" \
    "$DATA_DIR/defaults.json" \
    "$DATA_DIR/font-licenses" \
    "$DATA_DIR/logs" \
    "$DATA_DIR/resources" \
    "$DATA_DIR/runtime" \
    "$DATA_DIR/dependency-scripts" \
    "$DATA_DIR/ai" \
    "$CACHE_DIR" \
    "$WHISPER_CACHE_DIR" \
    "$HOME_TEST/.config/fish/conf.d/nemo-path.fish"; do
    [[ ! -e "$removed" ]] || fail "$scenario : résidu Nemo après désinstallation : $removed"
  done
  if [[ "$SHARED_CONFIG_DATA" == false ]]; then
    [[ ! -e "$CONFIG_DIR" ]] || fail "$scenario : le dossier de configuration Linux subsiste"
  else
    for removed in \
      "$CONFIG_DIR/providers.toml" \
      "$CONFIG_DIR/defaults.toml" \
      "$CONFIG_DIR/onboarding.toml" \
      "$CONFIG_DIR/onboarding.lock" \
      "$CONFIG_DIR/onboarding.toml.illisible-20261220T000000Z" \
      "$CONFIG_DIR/.onboarding.toml.123.abc.partial" \
      "$CONFIG_DIR/.asr-config-migration.lock" \
      "$CONFIG_DIR/audio-profile-migrated" \
      "$CONFIG_DIR/defaults.toml.pre-asr-v2.bak" \
      "$CONFIG_DIR/defaults.toml.20261220T000000Z.bak" \
      "$CONFIG_DIR/transcribe-sets" \
      "$CONFIG_DIR/ai" \
      "$CONFIG_DIR/pdf/themes"; do
      [[ ! -e "$removed" ]] || fail "$scenario : résidu de configuration macOS : $removed"
    done
  fi
  [[ -f "$DATA_DIR/vault/keep.txt" ]] || fail "$scenario : le vault par défaut a été supprimé"
}

run_scenarios() {
  # Installation actuelle : registre sous ai/, aucun fichier à l'ancien emplacement.
  new_home modern
  modern_registry
  output="$(run_uninstaller --dry-run)"
  [[ "$output" == *"Désinstallation Nemo ($OS)"* ]] || fail "le désinstalleur n'a pas pris la branche $OS"
  [[ "$output" == *'RETIRER les clés fournisseurs Nemo du trousseau système'* ]] \
    || fail "--dry-run n'annonce pas le retrait des clés"
  [[ "$output" == *'provider:stub'* ]] || fail "--dry-run ne liste pas les clés du trousseau"
  [[ "$output" != *'remove-all-credentials --yes'* ]] \
    || fail "--dry-run renvoie vers une commande Nemo qui n'existera plus après la désinstallation"
  if purge_was_called; then fail "--dry-run a retiré des clés"; fi
  [[ -f "$INSTALL_BIN/nemo" ]] || fail "--dry-run a supprimé le binaire"
  assert_untouched "--dry-run"

  output="$(run_uninstaller --yes)"
  purge_was_called || fail "le registre ai/ n'a pas déclenché le retrait des clés"
  [[ "$output" == *'provider:stub'* ]] || fail "les clés retirées n'ont pas été listées avant"
  [[ "$output" != *'remove-all-credentials --yes'* ]] \
    || fail "la liste des clés renvoie vers une commande Nemo qui n'existera plus"
  assert_uninstalled "installation actuelle"
  [[ ! -e "$HOME_TEST/.config/fish/conf.d" ]] || fail "le dossier Fish Nemo vide subsiste"
  grep -Fq '# user profile content' "$HOME_TEST/.profile" || fail "contenu utilisateur de .profile perdu"
  grep -Fq '# custom bash config' "$HOME_TEST/.bashrc" || fail "contenu utilisateur de .bashrc perdu"
  if grep -Fq '# Added by Nemo installer:' "$HOME_TEST/.profile" "$HOME_TEST/.bashrc"; then
    fail "un bloc PATH Nemo subsiste dans les profils shell"
  fi
  bash -n "$HOME_TEST/.profile" "$HOME_TEST/.bashrc"

  # Ancienne installation : registre à la racine de la configuration.
  new_home legacy
  printf '%s\n' 'providers = []' > "$CONFIG_DIR/providers.toml"
  run_uninstaller --yes >/dev/null
  purge_was_called || fail "l'ancien registre n'a pas déclenché le retrait des clés"
  assert_uninstalled "ancienne installation"

  # Profils tous supprimés : seules les liaisons nomment encore des clés laissées.
  new_home bindings-only
  mkdir -p "$CONFIG_DIR/ai"
  printf '%s\n' 'version = 1' > "$CONFIG_DIR/ai/credential-bindings.toml"
  run_uninstaller --yes >/dev/null
  purge_was_called || fail "les liaisons seules n'ont pas déclenché le retrait des clés"
  assert_uninstalled "liaisons seules"

  # Aucun registre : le trousseau n'est jamais sollicité.
  new_home no-registry
  run_uninstaller --yes >/dev/null
  [[ -z "$(calls)" ]] || fail "le binaire a été appelé sans registre : $(calls)"
  assert_uninstalled "sans registre"

  # Un retrait qui échoue arrête tout avant la moindre suppression.
  new_home purge-fails
  modern_registry
  if NEMO_STUB_PURGE_EXIT=1 run_uninstaller --yes >/dev/null 2>&1; then
    fail "la désinstallation a continué malgré l'échec du retrait des clés"
  fi
  [[ -f "$INSTALL_BIN/nemo" ]] || fail "échec du retrait : le binaire a été supprimé"
  [[ -f "$CONFIG_DIR/ai/providers.toml" ]] || fail "échec du retrait : le registre a été supprimé"
  assert_untouched "échec du retrait"

  # --keep-credentials laisse les clés, les liste et le dit à la fin.
  new_home keep
  modern_registry
  output="$(run_uninstaller --yes --keep-credentials)"
  if purge_was_called; then fail "--keep-credentials a retiré des clés"; fi
  [[ "$output" == *'CONSERVER les clés fournisseurs'* ]] || fail "--keep-credentials n'est pas annoncé"
  [[ "$output" == *'provider:stub'* ]] || fail "--keep-credentials ne liste pas les clés laissées"
  [[ "$output" == *'restent dans le trousseau système (service « nemo »), listées plus haut'* ]] \
    || fail "--keep-credentials ne rappelle pas les clés laissées"
  assert_uninstalled "--keep-credentials"

  # Inventaire impossible (aucun trousseau ne répond) : avec --keep-credentials, la
  # désinstallation va au bout, prévient et ne retire aucune clé.
  new_home list-fails-keep
  modern_registry
  output="$(NEMO_STUB_LIST_EXIT=1 run_uninstaller --yes --keep-credentials 2>&1)"
  if purge_was_called; then fail "--keep-credentials a retiré des clés alors que l'inventaire échouait"; fi
  [[ "$output" == *"n'ont pas pu être listées"* ]] \
    || fail "l'échec de l'inventaire des clés n'est pas signalé"
  [[ "$output" == *'restent dans le trousseau système (service « nemo »). '* ]] \
    || fail "--keep-credentials ne rappelle pas les clés laissées après un inventaire en échec"
  assert_uninstalled "inventaire en échec, clés gardées"

  # Sans --keep-credentials, un inventaire en échec n'ouvre aucune porte de sortie :
  # le retrait reste tenté, et son échec arrête tout (échec fermé).
  new_home list-fails-purge-fails
  modern_registry
  if NEMO_STUB_LIST_EXIT=1 NEMO_STUB_PURGE_EXIT=1 run_uninstaller --yes >/dev/null 2>&1; then
    fail "la désinstallation a continué sans trousseau et sans --keep-credentials"
  fi
  purge_was_called || fail "le retrait des clés n'a pas été tenté après un inventaire en échec"
  [[ -f "$INSTALL_BIN/nemo" ]] || fail "inventaire en échec : le binaire a été supprimé"
  assert_untouched "inventaire en échec, retrait en échec"

  # Binaire absent : refus avant toute suppression, sauf si l'on garde les clés.
  new_home no-binary
  modern_registry
  rm -f -- "$INSTALL_BIN/nemo"
  output="$(run_uninstaller --dry-run 2>&1)"
  [[ "$output" == *'la désinstallation s'"'"'arrêtera'* ]] || fail "--dry-run n'annonce pas le refus sans binaire"
  if run_uninstaller --yes >/dev/null 2>&1; then
    fail "la désinstallation a continué sans binaire pour retirer les clés"
  fi
  assert_untouched "binaire absent"
  output="$(run_uninstaller --yes --keep-credentials 2>&1)"
  [[ "$output" == *'ne peuvent pas être listées'* ]] || fail "--keep-credentials sans binaire ne prévient pas"
  [[ "$output" == *'restent dans le trousseau système (service « nemo »). '* ]] \
    || fail "--keep-credentials sans binaire ne rappelle pas les clés laissées"
  assert_uninstalled "binaire absent, clés gardées"

  # Un registre symbolique est refusé, même en prévisualisation.
  new_home symlinked-registry
  mkdir -p "$CONFIG_DIR/ai" "$TEMP_DIR/elsewhere"
  printf '%s\n' 'providers = []' > "$TEMP_DIR/elsewhere/providers.toml"
  ln -s "$TEMP_DIR/elsewhere/providers.toml" "$CONFIG_DIR/ai/providers.toml"
  if run_uninstaller --dry-run >/dev/null 2>&1; then
    fail "un registre symbolique a été accepté"
  fi
  [[ -z "$(calls)" ]] || fail "le binaire a été appelé pour un registre symbolique"
  assert_untouched "registre symbolique"


  # Dossier de données qui est lui-même un vault : son ai/ n'est jamais touché.
  new_home data-is-vault
  printf '%s\n' 'version = 1' > "$DATA_DIR/nemo-vault.toml"
  mkdir -p "$DATA_DIR/ai/runs/run-1"
  printf '%s\n' 'run' > "$DATA_DIR/ai/runs/run-1/manifest.json"
  output="$(run_uninstaller --yes)"
  [[ "$(grep -c "PRÉSERVER $DATA_DIR/ai" <<<"$output")" == 1 ]] \
    || fail "le ai/ d'un vault n'est pas annoncé une fois comme préservé"
  [[ -f "$DATA_DIR/ai/runs/run-1/manifest.json" ]] || fail "le ai/ d'un vault a été supprimé"
}

for OS in Linux Darwin; do
  fake_uname "$OS"
  run_scenarios
done

printf 'Désinstallation Linux et macOS : tests réussis (clés retirées ou gardées sur demande, vaults préservés, résidus gérés supprimés).\n'
