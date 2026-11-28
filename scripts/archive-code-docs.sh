#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
DOWNLOADS_DIR="${XDG_DOWNLOAD_DIR:-}"

if [[ -z "$DOWNLOADS_DIR" ]] && command -v xdg-user-dir >/dev/null 2>&1; then
    DOWNLOADS_DIR="$(xdg-user-dir DOWNLOAD)"
fi
DOWNLOADS_DIR="${DOWNLOADS_DIR:-$HOME/Downloads}"

mkdir -p -- "$DOWNLOADS_DIR"
archive_name="nemo-code-docs_$(date +%Y%m%d_%H%M%S).tar.gz"
archive_path="$DOWNLOADS_DIR/$archive_name"
file_list="$(mktemp)"
trap 'rm -f -- "$file_list"' EXIT

cd "$ROOT_DIR"
git ls-files --cached --others --exclude-standard -z > "$file_list"

files=()
while IFS= read -r -d '' path; do
    [[ -f "$path" ]] || continue

    case "$path" in
        docs/*)
            case "$path" in
                *.md|*.mdx|*.rst|*.adoc|*.txt) files+=("$path") ;;
            esac
            ;;
        README*|CHANGELOG*|CONTRIBUTING*|CODE_OF_CONDUCT*|SECURITY*|LICENSE*)
            files+=("$path")
            ;;
        crates/*|scripts/*|schemas/*|templates/*|prompts/*|config/*|docs/*)
            case "$path" in
                *.rs|*.sh|*.ps1|*.psm1|*.psd1|*.js|*.ts|*.tsx|*.jsx|*.html|*.css|*.scss|*.sql|*.py|\
                *.toml|*.json|*.yaml|*.yml|*.md|*.mdx|*.rst|*.adoc|*.txt|*.typ)
                    files+=("$path")
                    ;;
            esac
            ;;
        Cargo.toml|Cargo.lock|rust-toolchain.toml|rustfmt.toml|.editorconfig|.gitattributes|.cargo/config.toml|.github/workflows/*.yml|.github/workflows/*.yaml)
            files+=("$path")
            ;;
    esac
done < "$file_list"

if ((${#files[@]} == 0)); then
    printf 'Aucun fichier de code ou de documentation à archiver.\n' >&2
    exit 1
fi

tar -czf "$archive_path" -- "${files[@]}"
printf 'Archive créée : %s (%d fichiers)\n' "$archive_path" "${#files[@]}"
