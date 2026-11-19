#!/usr/bin/env bash
set -Eeuo pipefail

fail() {
  printf 'ERREUR: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
Usage: scripts/install-cloudflared.sh

Installe cloudflared pour l'utilisateur courant ou via le gestionnaire natif
disponible. Aucun compte Cloudflare n'est créé.
EOF
}

while (($#)); do
  case "$1" in
    -h|--help)
      usage
      exit 0
      ;;
    *)
      fail "option inconnue : $1"
      ;;
  esac
done

os="$(uname -s)"
case "$os" in
  Linux)
    command -v curl >/dev/null 2>&1 || fail "curl est requis ; installe curl puis relance le script"
    arch="$(uname -m)"
    case "$arch" in
      x86_64|amd64) asset="cloudflared-linux-amd64" ;;
      aarch64|arm64) asset="cloudflared-linux-arm64" ;;
      armv7l|armv7) asset="cloudflared-linux-arm" ;;
      i386|i686) asset="cloudflared-linux-386" ;;
      *) fail "architecture Linux non prise en charge automatiquement : $arch" ;;
    esac
    install_dir="${HOME:?HOME doit être défini}/.local/bin"
    mkdir -p "$install_dir"
    temporary="$(mktemp "$install_dir/.cloudflared.XXXXXX")"
    trap 'rm -f -- "$temporary"' EXIT
    curl --fail --location --proto '=https' \
      "https://github.com/cloudflare/cloudflared/releases/latest/download/$asset" \
      --output "$temporary"
    chmod 0755 "$temporary"
    mv -f -- "$temporary" "$install_dir/cloudflared"
    trap - EXIT
    "$install_dir/cloudflared" --version
    printf '\ncloudflared installé : %s\n' "$install_dir/cloudflared"
    printf 'Relance les imports avec : nemo ingest add --upload --upload-tunnel ...\n'
    ;;
  Darwin)
    command -v brew >/dev/null 2>&1 || fail "Homebrew est requis sur macOS ; https://brew.sh"
    brew install cloudflared
    cloudflared --version
    ;;
  MINGW*|MSYS*|CYGWIN*)
    command -v winget >/dev/null 2>&1 || fail "winget est requis sur Windows"
    winget install --id Cloudflare.cloudflared --exact --accept-package-agreements --accept-source-agreements
    ;;
  *)
    fail "OS non pris en charge automatiquement : $os"
    ;;
esac
